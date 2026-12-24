//! Port of `poketext/evaluation/baselines.py`: the `PokerAgent` interface, `RouterAgent`
//! (wraps any [`Decider`]) and the calibrated baseline opponents
//! (TAG, LAG, Nit, CallingStation, NonStationaryTilt, RandomLegal).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use poketext_core::cards::seeded_rng;
use poketext_core::schema::{ActionType, DecisionResponse, GameState, LegalAction, Street};
use poketext_core::{Decider, PoketextError, Result};
use rand::rngs::StdRng;
use rand::Rng;
use serde_json::Map;

use crate::fast_eval::fast_estimate_equity_random;
use crate::util::{choice, fast_card_from_str, py_round};

/// Protocol-level agent (receives a structured `GameState`, returns a `DecisionResponse`).
pub trait PokerAgent: Send {
    /// Identifier used in benchmark logs and summaries.
    fn name(&self) -> String;
    /// Choose an action given a validated `GameState`.
    fn act(&mut self, state: &GameState) -> Result<DecisionResponse>;
}

/// Wraps a shared decision router as a benchmarkable `PokerAgent`.
pub struct RouterAgent {
    pub router: Arc<dyn Decider>,
    name: String,
}

impl RouterAgent {
    pub const DEFAULT_NAME: &'static str = "PoketextHybridDCFR";

    pub fn new(router: Arc<dyn Decider>, agent_name: impl Into<String>) -> Self {
        Self { router, name: agent_name.into() }
    }
}

impl PokerAgent for RouterAgent {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn act(&mut self, state: &GameState) -> Result<DecisionResponse> {
        self.router.decide(state)
    }
}

/// Quick Chen-inspired preflop strength score in [0, 1].
#[inline]
pub fn preflop_strength_score(c1: u8, c2: u8) -> f64 {
    let (r1, s1) = ((c1 >> 2) as i32, c1 & 3);
    let (r2, s2) = ((c2 >> 2) as i32, c2 & 3);
    let (hi, lo) = if r1 >= r2 { (r1, r2) } else { (r2, r1) };
    let mut score = (hi as f64 + 2.0) / 14.0 * 0.55 + (lo as f64 + 2.0) / 14.0 * 0.25;
    if r1 == r2 {
        score += 0.28 + (hi as f64 / 12.0) * 0.12;
    }
    if s1 == s2 {
        score += 0.08;
    }
    let gap = hi - lo;
    if gap == 1 {
        score += 0.05;
    } else if gap == 2 {
        score += 0.02;
    } else if gap >= 4 {
        score -= 0.06;
    }
    score.clamp(0.0, 1.0)
}

#[inline]
fn simple_response(
    state: &GameState,
    act: ActionType,
    amount: f64,
    tier: String,
    latency_ms: f64,
    with_ev: bool,
) -> DecisionResponse {
    DecisionResponse {
        hand_id: state.hand_id.clone(),
        recommended_action: act,
        amount,
        strategy: vec![(act.as_str().to_string(), 1.0)],
        action_evs: if with_ev { vec![(act.as_str().to_string(), 0.0)] } else { Vec::new() },
        engine_tier: tier,
        exploitability_pct_pot: None,
        iterations: 0,
        latency_ms,
        metadata: Map::new(),
    }
}

/// Parametric heuristic opponent (Python `_HeuristicBaseline`).
pub struct HeuristicBaseline {
    name: String,
    tier: String,
    pub vpip_threshold: f64,
    pub aggression: f64,
    pub bluff_freq: f64,
    pub call_looseness: f64,
    pub rng: StdRng,
    pub equity_samples: usize,
}

impl HeuristicBaseline {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        agent_name: impl Into<String>,
        vpip_threshold: f64,
        aggression: f64,
        bluff_freq: f64,
        call_looseness: f64,
        seed: u64,
        equity_samples: usize,
    ) -> Self {
        let name = agent_name.into();
        let tier = format!("baseline_{name}");
        Self {
            name,
            tier,
            vpip_threshold,
            aggression,
            bluff_freq,
            call_looseness,
            rng: seeded_rng(seed),
            equity_samples,
        }
    }

    /// Disciplined TAG (Python `TightAggressiveBaseline`, defaults seed=101, samples=120).
    pub fn tight_aggressive(seed: u64, equity_samples: usize) -> Self {
        Self::new("TAG_Baseline", 0.48, 0.55, 0.14, 0.02, seed, equity_samples)
    }
    /// Wide, high-aggression LAG (Python `LooseAggressiveBaseline`, defaults 202/120).
    pub fn loose_aggressive(seed: u64, equity_samples: usize) -> Self {
        Self::new("LAG_Baseline", 0.32, 0.85, 0.32, 0.06, seed, equity_samples)
    }
    /// Passive loose caller (Python `CallingStationBaseline`, defaults 303/100).
    pub fn calling_station(seed: u64, equity_samples: usize) -> Self {
        Self::new("CallingStation_Baseline", 0.22, 0.10, 0.03, 0.22, seed, equity_samples)
    }
    /// Tight over-folder (Python `NitBaseline`, defaults 355/100).
    pub fn nit(seed: u64, equity_samples: usize) -> Self {
        Self::new("Nit_Baseline", 0.66, 0.22, 0.03, -0.12, seed, equity_samples)
    }

    fn pick_action(&mut self, state: &GameState, legal: &[LegalAction], strength: f64, to_call: f64, pot: f64) -> (ActionType, f64) {
        let get = |a: ActionType| legal.iter().find(|la| la.action == a);
        let raise_la = get(ActionType::Raise).or_else(|| get(ActionType::Bet)).or_else(|| get(ActionType::AllIn));
        let first = |legal: &[LegalAction]| legal.first().map(|la| (la.action, la.min_amount)).unwrap_or((ActionType::Fold, 0.0));

        if to_call > 0.0 {
            let pot_odds = to_call / (pot + to_call);
            if let Some(rl) = raise_la {
                let strong = strength >= 0.78 - 0.12 * self.aggression;
                if strong || (self.rng.gen::<f64>() < self.bluff_freq * 0.45 && strength >= 0.30) {
                    let target = state.current_bet() + to_call.max(0.75 * (pot + to_call));
                    let amt = rl.min_amount.max(rl.max_amount.min(target));
                    return (rl.action, py_round(amt, 4));
                }
            }
            let call_cutoff = if state.street == Street::Preflop {
                self.vpip_threshold
            } else {
                (pot_odds - self.call_looseness).max(0.05)
            };
            if let Some(c) = get(ActionType::Call) {
                if strength >= call_cutoff {
                    return (ActionType::Call, c.min_amount);
                }
            }
            if get(ActionType::Fold).is_some() {
                return (ActionType::Fold, 0.0);
            }
            return first(legal);
        }

        let bet_cutoff = 0.64 - 0.14 * self.aggression;
        if let Some(rl) = raise_la {
            if strength >= bet_cutoff || self.rng.gen::<f64>() < self.bluff_freq {
                let size_mult = if state.street == Street::Preflop { 2.5 * state.big_blind } else { 0.66 * pot };
                let target = state.hero().committed_street + size_mult;
                let amt = rl.min_amount.max(rl.max_amount.min(target));
                return (rl.action, py_round(amt, 4));
            }
        }
        if get(ActionType::Check).is_some() {
            return (ActionType::Check, 0.0);
        }
        first(legal)
    }
}

impl PokerAgent for HeuristicBaseline {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn act(&mut self, state: &GameState) -> Result<DecisionResponse> {
        let t0 = Instant::now();
        let c1 = fast_card_from_str(&state.hole_cards[0])?;
        let c2 = fast_card_from_str(&state.hole_cards[1])?;
        state.try_hero()?;
        let to_call = state.to_call();
        let pot = state.big_blind.max(state.pot());
        let strength = if state.street == Street::Preflop {
            preflop_strength_score(c1, c2)
        } else {
            let mut board = [0u8; 5];
            let mut board_len = 0usize;
            for c in state.board.iter().take(5) {
                board[board_len] = fast_card_from_str(c)?;
                board_len += 1;
            }
            let n_opp = state.seats.iter().filter(|s| s.in_hand).count().saturating_sub(1).max(1);
            fast_estimate_equity_random((c1, c2), &board[..board_len], n_opp, self.equity_samples, &mut self.rng)
        };
        let (act, amount) = self.pick_action(state, &state.legal_actions, strength, to_call, pot);
        Ok(simple_response(
            state,
            act,
            amount,
            self.tier.clone(),
            t0.elapsed().as_secs_f64() * 1000.0,
            true,
        ))
    }
}

/// Tight for the first `switch_after_hands` hands, then maniacal tilt.
pub struct NonStationaryTiltBaseline {
    switch: usize,
    last_hand_id: String,
    seen_hands: HashSet<String>,
    nit: HeuristicBaseline,
    maniac: HeuristicBaseline,
}

impl NonStationaryTiltBaseline {
    /// Python defaults: switch_after_hands=60, seed=505, equity_samples=100.
    pub fn new(switch_after_hands: usize, seed: u64, equity_samples: usize) -> Self {
        Self {
            switch: switch_after_hands,
            last_hand_id: String::new(),
            seen_hands: HashSet::new(),
            nit: HeuristicBaseline::nit(seed, equity_samples),
            maniac: HeuristicBaseline::new("Tilted_Maniac", 0.18, 0.95, 0.48, 0.18, seed + 1, equity_samples),
        }
    }
}

impl PokerAgent for NonStationaryTiltBaseline {
    fn name(&self) -> String {
        "NonStationary_Tilt_Baseline".into()
    }
    fn act(&mut self, state: &GameState) -> Result<DecisionResponse> {
        if self.last_hand_id != state.hand_id {
            self.last_hand_id.clone_from(&state.hand_id);
            if self.seen_hands.len() <= self.switch && !self.seen_hands.contains(&state.hand_id) {
                self.seen_hands.insert(state.hand_id.clone());
            }
        }
        if self.seen_hands.len() <= self.switch {
            self.nit.act(state)
        } else {
            self.maniac.act(state)
        }
    }
}

/// Uniform random legal-action opponent (smoke-test control).
pub struct RandomLegalBaseline {
    rng: StdRng,
}

impl RandomLegalBaseline {
    /// Python default seed=404.
    pub fn new(seed: u64) -> Self {
        Self { rng: seeded_rng(seed) }
    }
}

impl PokerAgent for RandomLegalBaseline {
    fn name(&self) -> String {
        "RandomLegal_Baseline".into()
    }
    fn act(&mut self, state: &GameState) -> Result<DecisionResponse> {
        let la = choice(&mut self.rng, &state.legal_actions)?;
        let action = la.action;
        let min_amount = la.min_amount;
        let max_amount = la.max_amount;
        let amt = if action.is_aggressive() {
            py_round(min_amount + self.rng.gen::<f64>() * (max_amount - min_amount).max(0.0), 4)
        } else {
            min_amount
        };
        Ok(simple_response(state, action, amt, "baseline_random".into(), 0.0, false))
    }
}

/// Port of `api._make_opponent(kind, seed)` (benchmark opponents with Python default samples).
pub fn make_opponent(kind: &str, seed: u64) -> Result<Box<dyn PokerAgent>> {
    let k = kind.trim().to_lowercase();
    Ok(match k.as_str() {
        "tag" => Box::new(HeuristicBaseline::tight_aggressive(seed, 120)),
        "lag" => Box::new(HeuristicBaseline::loose_aggressive(seed, 120)),
        "calling_station" => Box::new(HeuristicBaseline::calling_station(seed, 100)),
        "nit" => Box::new(HeuristicBaseline::nit(seed, 100)),
        "tilt_drift" => Box::new(NonStationaryTiltBaseline::new(40, seed, 100)),
        "random" => Box::new(RandomLegalBaseline::new(seed)),
        _ => return Err(PoketextError::invalid(format!("Unsupported opponent archetype: '{kind}'"))),
    })
}

/// Custom-table bot for a controller string (Python `CustomTableManager._get_bot`).
pub fn bot_for_controller(controller: &str, seat_idx: usize) -> Box<dyn PokerAgent> {
    let s = 1000 + seat_idx as u64 * 37;
    match controller {
        "bot_lag" => Box::new(HeuristicBaseline::loose_aggressive(s, 90)),
        "bot_calling_station" => Box::new(HeuristicBaseline::calling_station(s, 80)),
        "bot_nit" => Box::new(HeuristicBaseline::nit(s, 80)),
        "bot_tilt" => Box::new(NonStationaryTiltBaseline::new(20, s, 80)),
        _ => Box::new(HeuristicBaseline::tight_aggressive(s, 90)),
    }
}
