//! Hybrid preflop, postflop, and exact river decision router.
use crate::{
    backends::{ExternalSolverBackend, NullExternalSolverBackend},
    postflop_solver::{DepthLimitedPostflopSolver, PostflopDepthLimitedConfig},
    preflop::{ActionValues, PreflopEngine},
    subgame_cfr::{RiverDCFRSolver, RiverSolverConfig},
};
use parking_lot::Mutex;
use poketext_core::cards::{canonical_combo, card_from_str, estimate_equity, seeded_rng};
use poketext_core::schema::{ActionType, DecisionResponse, GameState, Street};
use poketext_core::{Decider, OpponentModel, PoketextError, Result as CoreResult};
use rand::rngs::StdRng;
use rand::Rng;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

pub use poketext_core::schema::classify_node_key;

#[derive(Debug, Clone, Default)]
pub struct RouterMetrics {
    pub total_requests: u64,
    pub tier_counts: std::collections::BTreeMap<String, u64>,
    pub latencies_ms: Vec<f64>,
    /// River-only DCFR exploitabilities (% of pot). Previously mixed all postflop streets
    /// (matching the Python spec); turn and flop solves are now tracked separately below.
    pub river_exploitabilities: Vec<f64>,
    pub turn_exploitabilities: Vec<f64>,
    pub flop_exploitabilities: Vec<f64>,
    pub rnr_activations: u64,
}
impl RouterMetrics {
    fn mean_rounded(v: &[f64]) -> Value {
        if v.is_empty() {
            Value::Null
        } else {
            json!((v.iter().sum::<f64>() / v.len() as f64 * 10000.0).round() / 10000.0)
        }
    }
    pub fn summary(&self) -> Value {
        let mut l = self.latencies_ms.clone();
        l.sort_by(f64::total_cmp);
        let n = l.len();
        let avg_river = Self::mean_rounded(&self.river_exploitabilities);
        let avg_turn = Self::mean_rounded(&self.turn_exploitabilities);
        let avg_flop = Self::mean_rounded(&self.flop_exploitabilities);
        let total_postflop_n = self.river_exploitabilities.len()
            + self.turn_exploitabilities.len()
            + self.flop_exploitabilities.len();
        let avg_postflop = if total_postflop_n == 0 {
            Value::Null
        } else {
            let sum: f64 = self
                .river_exploitabilities
                .iter()
                .chain(&self.turn_exploitabilities)
                .chain(&self.flop_exploitabilities)
                .sum();
            json!((sum / total_postflop_n as f64 * 10000.0).round() / 10000.0)
        };
        json!({
            "total_requests": self.total_requests,
            "tier_counts": self.tier_counts,
            "rnr_activations": self.rnr_activations,
            "latency_p50_ms": if n == 0 { 0.0 } else { (l[n / 2] * 1000.0).round() / 1000.0 },
            "latency_p95_ms": if n == 0 { 0.0 } else { (l[((n as f64 * 0.95) as usize).min(n - 1)] * 1000.0).round() / 1000.0 },
            "avg_river_exploitability_pct_pot": avg_river,
            "avg_turn_exploitability_pct_pot": avg_turn,
            "avg_flop_exploitability_pct_pot": avg_flop,
            "avg_postflop_exploitability_pct_pot": avg_postflop
        })
    }
}
struct State {
    rng: StdRng,
    metrics: RouterMetrics,
}
pub struct HybridDecisionRouter {
    pub opponent_modeler: Option<Arc<dyn OpponentModel>>,
    pub enable_rnr: bool,
    pub enable_depth_limited_postflop: bool,
    pub sampling_mode: String,
    pub equity_samples: usize,
    pub preflop_engine: Mutex<PreflopEngine>,
    pub river_solver: RiverDCFRSolver,
    pub postflop_solver: DepthLimitedPostflopSolver,
    pub external_backend: Arc<dyn ExternalSolverBackend>,
    pub telemetry_log_path: Option<PathBuf>,
    state: Mutex<State>,
}
struct RnrInfo {
    p: f64,
    facing: Option<std::collections::BTreeMap<String, f64>>,
    unopened: Option<std::collections::BTreeMap<String, f64>>,
    villain_id: Option<String>,
    metadata: Map<String, Value>,
}
impl Default for HybridDecisionRouter {
    fn default() -> Self {
        Self::new()
    }
}
impl HybridDecisionRouter {
    pub fn new() -> Self {
        Self::with_config(
            RiverSolverConfig::default(),
            PostflopDepthLimitedConfig::default(),
            "mixed",
            2026,
            250,
        )
    }
    pub fn with_config(
        river: RiverSolverConfig,
        postflop: PostflopDepthLimitedConfig,
        sampling_mode: &str,
        seed: u64,
        equity_samples: usize,
    ) -> Self {
        Self {
            opponent_modeler: None,
            enable_rnr: false,
            enable_depth_limited_postflop: true,
            sampling_mode: sampling_mode.into(),
            equity_samples,
            preflop_engine: Mutex::new(PreflopEngine::default()),
            river_solver: RiverDCFRSolver::new(river),
            postflop_solver: DepthLimitedPostflopSolver::new(postflop),
            external_backend: Arc::new(NullExternalSolverBackend),
            telemetry_log_path: None,
            state: Mutex::new(State {
                rng: seeded_rng(seed),
                metrics: RouterMetrics::default(),
            }),
        }
    }
    pub fn metrics(&self) -> Value {
        self.state.lock().metrics.summary()
    }
    pub fn with_telemetry_log_path(mut self, path: Option<PathBuf>) -> Self {
        self.telemetry_log_path = path;
        self
    }
    fn query_rnr(&self, state: &GameState) -> RnrInfo {
        let mut metadata = Map::new();
        metadata.insert("rnr_active".into(), json!(false));
        let mut inactive = |extra: &[(&str, Value)]| {
            for (k, v) in extra {
                metadata.insert((*k).into(), v.clone());
            }
            RnrInfo {
                p: 0.0,
                facing: None,
                unopened: None,
                villain_id: None,
                metadata: metadata.clone(),
            }
        };
        if !self.enable_rnr || self.opponent_modeler.is_none() || !state.is_heads_up_postflop() {
            return inactive(&[]);
        }
        let Some(villain) = state
            .active_seats()
            .into_iter()
            .find(|s| s.seat != state.hero_seat)
        else {
            return inactive(&[]);
        };
        // In subgame_cfr::model_strategy, `facing` is ALWAYS applied to villain facing-bet nodes
        // (fold/call/raise) and `unopened` is ALWAYS applied to villain unopened nodes (check/bet).
        // On preflop, PreflopEngine::evaluate uses `villain_bias["fold"]` from the node villain
        // faces if hero raises (preflop_vs_open on RFI, preflop_vs_3bet when facing an open/3bet).
        let (facing_key, unopened_key) = match state.street {
            Street::Preflop => {
                let raises = state
                    .actions
                    .iter()
                    .filter(|a| a.street == Street::Preflop && a.action.is_aggressive())
                    .count();
                (
                    if raises == 0 {
                        "preflop_vs_open"
                    } else {
                        "preflop_vs_3bet"
                    },
                    None,
                )
            }
            Street::Flop => ("flop_vs_cbet", Some("flop_cbet")),
            Street::Turn => ("turn_vs_bet", Some("turn_barrel")),
            Street::River => ("river_vs_bet", Some("river_bet")),
        };
        let model = self.opponent_modeler.as_ref().unwrap();
        let f = model.get_rnr_guidance(&villain.player_id, facing_key);
        let u = unopened_key.map(|key| model.get_rnr_guidance(&villain.player_id, key));
        let p_f = f.get("rnr_p").and_then(Value::as_f64).unwrap_or(0.0);
        let p_u = u
            .as_ref()
            .and_then(|v| v.get("rnr_p"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let p = p_f.max(p_u).clamp(0.0, 1.0);
        let guidance_meta = |g: &Value| {
            let mut d = std::collections::BTreeMap::new();
            if let Some(o) = g.get("villain_posterior").and_then(Value::as_object) {
                for (k, v) in o {
                    if let Some(v) = v.as_f64() {
                        d.insert(k.clone(), v);
                    }
                }
            }
            d
        };
        if p <= 1e-6 {
            metadata.insert("villain_id".into(), json!(villain.player_id));
            metadata.insert(
                "villain_archetype".into(),
                f.get("dominant_archetype").cloned().unwrap_or(Value::Null),
            );
            metadata.insert(
                "rnr_reason".into(),
                f.get("reason").cloned().unwrap_or(Value::Null),
            );
            return RnrInfo {
                p: 0.0,
                facing: None,
                unopened: None,
                villain_id: Some(villain.player_id.clone()),
                metadata,
            };
        }
        let primary = if p_f >= p_u {
            &f
        } else {
            u.as_ref().unwrap_or(&f)
        };
        metadata.insert("rnr_active".into(), json!(true));
        metadata.insert("rnr_p".into(), json!((p * 10000.0).round() / 10000.0));
        metadata.insert("villain_id".into(), json!(villain.player_id));
        metadata.insert(
            "villain_node".into(),
            primary.get("node_key").cloned().unwrap_or(Value::Null),
        );
        metadata.insert(
            "villain_archetype".into(),
            primary
                .get("dominant_archetype")
                .cloned()
                .unwrap_or(Value::Null),
        );
        metadata.insert(
            "confidence_gap".into(),
            json!(primary
                .get("confidence_gap")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)),
        );
        metadata.insert(
            "drift_alert".into(),
            primary.get("drift_alert").cloned().unwrap_or(Value::Null),
        );
        metadata.insert(
            "rnr_reason".into(),
            primary.get("reason").cloned().unwrap_or(Value::Null),
        );
        RnrInfo {
            p,
            facing: (p_f > 1e-6).then(|| guidance_meta(&f)),
            unopened: u.as_ref().filter(|_| p_u > 1e-6).map(guidance_meta),
            villain_id: Some(villain.player_id.clone()),
            metadata,
        }
    }
    fn sample(&self, strat: &[(String, f64)]) -> String {
        if strat.is_empty() {
            return "fold".into();
        }
        if self.sampling_mode == "argmax" {
            return strat
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|x| x.0.clone())
                .unwrap_or_else(|| "fold".into());
        }
        let mut s = self.state.lock();
        let x = s.rng.gen::<f64>();
        let mut acc = 0.0;
        for (k, v) in strat {
            acc += v;
            if x <= acc {
                return k.clone();
            }
        }
        strat
            .last()
            .map(|x| x.0.clone())
            .unwrap_or_else(|| "fold".into())
    }
    fn action_for(&self, key: &str, amount: f64, state: &GameState) -> (ActionType, f64) {
        let desired = match key {
            "fold" => ActionType::Fold,
            "check" => ActionType::Check,
            "call" => ActionType::Call,
            k if k.starts_with("bet") => ActionType::Bet,
            "all_in" => ActionType::AllIn,
            k if k.starts_with("raise") => ActionType::Raise,
            _ => ActionType::Fold,
        };
        let action = if state.legal_actions.iter().any(|x| x.action == desired) {
            desired
        } else if matches!(
            desired,
            ActionType::Bet | ActionType::Raise | ActionType::AllIn
        ) {
            state
                .legal_actions
                .iter()
                .find(|x| x.action.is_aggressive())
                .map(|x| x.action)
                .unwrap_or(desired)
        } else if state
            .legal_actions
            .iter()
            .any(|x| x.action == ActionType::Check)
        {
            ActionType::Check
        } else if state
            .legal_actions
            .iter()
            .any(|x| x.action == ActionType::Call)
        {
            ActionType::Call
        } else if state
            .legal_actions
            .iter()
            .any(|x| x.action == ActionType::Fold)
        {
            ActionType::Fold
        } else {
            state
                .legal_actions
                .first()
                .map(|x| x.action)
                .unwrap_or(ActionType::Check)
        };
        let amount = state
            .legal_actions
            .iter()
            .find(|x| x.action == action)
            .map(|la| {
                if matches!(
                    action,
                    ActionType::Bet | ActionType::Raise | ActionType::AllIn
                ) {
                    legal_amount(amount, la.min_amount, la.max_amount)
                } else if action == ActionType::Call {
                    la.max_amount
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        (action, amount)
    }
    #[allow(clippy::too_many_arguments)]
    fn basic_response(
        &self,
        state: &GameState,
        strat: Vec<(String, f64)>,
        ev: Vec<(String, f64)>,
        tier: &str,
        iterations: i64,
        exploit: Option<f64>,
        meta: Map<String, Value>,
        target: f64,
        t0: Instant,
    ) -> DecisionResponse {
        let pick = self.sample(&strat);
        let (action, amount) = self.action_for(&pick, target, state);
        DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action: action,
            amount,
            strategy: strat,
            action_evs: ev,
            engine_tier: tier.into(),
            exploitability_pct_pot: exploit,
            iterations,
            latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
            metadata: meta,
        }
    }
    fn preflop(
        &self,
        state: &GameState,
        t0: Instant,
        rnr: &RnrInfo,
    ) -> CoreResult<DecisionResponse> {
        let pf = self
            .preflop_engine
            .lock()
            .lookup(state, rnr.p, rnr.facing.as_ref())
            .map_err(PoketextError::Other)?;
        let owned = |a: &ActionValues| a.as_slice().iter().map(|&(k, v)| (k.into(), v)).collect();
        let (strat, ev) = (owned(&pf.strategy), owned(&pf.action_evs));
        let mut meta = Map::with_capacity(6 + rnr.metadata.len());
        meta.insert("spot_label".into(), json!(pf.spot_label()));
        meta.insert("position".into(), json!(pf.position));
        meta.extend(pf.adjustments());
        meta.extend(rnr.metadata.clone());
        Ok(self.basic_response(
            state,
            strat,
            ev,
            "preflop_lookup",
            0,
            None,
            meta,
            pf.bet_target_bb * state.big_blind,
            t0,
        ))
    }
    fn postflop(
        &self,
        state: &GameState,
        t0: Instant,
        rnr: &RnrInfo,
    ) -> CoreResult<DecisionResponse> {
        let board: Vec<u8> = state
            .board
            .iter()
            .map(|c| card_from_str(c))
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| PoketextError::InvalidInput(e.to_string()))?;
        let hero = canonical_combo(
            card_from_str(&state.hole_cards[0])
                .map_err(|e| PoketextError::InvalidInput(e.to_string()))?,
            card_from_str(&state.hole_cards[1])
                .map_err(|e| PoketextError::InvalidInput(e.to_string()))?,
        );
        let villain_profile = if self.enable_rnr && rnr.p > 1e-6 {
            self.opponent_modeler
                .as_ref()
                .zip(rnr.villain_id.as_deref())
                .and_then(|(model, vid)| {
                    let prof = model.get_profile(vid);
                    let hands_played = prof.get("hands_played").and_then(Value::as_i64)?;
                    let hud = prof.get("hud_stats")?.as_object()?;
                    let vpip = hud.get("vpip").and_then(Value::as_f64)?;
                    let pfr = hud.get("pfr").and_then(Value::as_f64);
                    let three_bet = hud.get("three_bet").and_then(Value::as_f64);
                    Some(crate::preflop::OpponentRangeProfile {
                        hands_played,
                        vpip,
                        pfr,
                        three_bet,
                        rnr_p: rnr.p,
                    })
                })
        } else {
            None
        };
        let (oop, ip, _, range_conditioned) = self
            .preflop_engine
            .lock()
            .estimate_postflop_hu_ranges_conditioned(
                state,
                &board.iter().copied().collect(),
                villain_profile.as_ref(),
            )
            .map_err(PoketextError::Other)?;
        if state.street != Street::River && self.external_backend.is_available() {
            if let Some(output) = self
                .external_backend
                .solve_postflop(state, &oop, &ip, state.time_budget_ms)
                .map_err(PoketextError::Other)?
            {
                let strategy: Vec<_> = output.strategy.into_iter().collect();
                let action_evs: Vec<_> = output.action_evs.into_iter().collect();
                let chosen = self.sample(&strategy);
                let target = output.action_amounts.get(&chosen).copied().unwrap_or(0.0);
                let (action, amount) = self.action_for(&chosen, target, state);
                let tier = output.backend_name.clone();
                let mut metadata = rnr.metadata.clone();
                metadata.insert("backend_name".into(), json!(tier));
                return Ok(DecisionResponse {
                    hand_id: state.hand_id.clone(),
                    recommended_action: action,
                    amount,
                    strategy,
                    action_evs,
                    engine_tier: tier,
                    exploitability_pct_pot: output.exploitability_pct_pot,
                    iterations: output.iterations,
                    latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    metadata,
                });
            }
        }
        let order = state.postflop_order();
        if order.len() < 2 {
            return self.fallback(state, t0, rnr);
        }
        let oop_s = state.seat(order[0]).unwrap();
        let ip_s = state.seat(order[1]).unwrap();
        let acting = if state.hero_seat == order[0] { 0 } else { 1 };
        let pot =
            (state.pot() - oop_s.committed_street - ip_s.committed_street).max(state.big_blind);
        let stack = (oop_s.stack + oop_s.committed_street).min(ip_s.stack + ip_s.committed_street);
        let acts: Vec<_> = state
            .actions
            .iter()
            .filter(|a| a.street == state.street)
            .collect();
        let checks = acts
            .iter()
            .rev()
            .take_while(|a| a.action == ActionType::Check)
            .count();
        let raises = acts.iter().filter(|a| a.action.is_aggressive()).count();
        let mut flop_meta: Option<(String, bool)> = None;
        let solved = if state.street == Street::River {
            let mut river_config = self.river_solver.config.clone();
            river_config.time_budget_ms = river_config
                .time_budget_ms
                .min(((state.time_budget_ms.max(0) as f64 * 0.85) as u64).max(150));
            RiverDCFRSolver::new(river_config).solve(
                &board,
                &oop,
                &ip,
                pot,
                stack,
                acting,
                oop_s.committed_street,
                ip_s.committed_street,
                checks,
                raises,
                Some(hero),
                state.rake_pct,
                state.rake_cap,
                rnr.p,
                rnr.facing.as_ref(),
                rnr.unopened.as_ref(),
            )
        } else if state.street == Street::Turn {
            self.postflop_solver.solve_turn(
                &board,
                &oop,
                &ip,
                pot,
                stack,
                acting,
                oop_s.committed_street,
                ip_s.committed_street,
                checks,
                raises,
                Some(hero),
                state.rake_pct,
                state.rake_cap,
                rnr.p,
                rnr.facing.as_ref(),
                rnr.unopened.as_ref(),
                Some(state.time_budget_ms.max(1) as u64),
            )
        } else {
            self.postflop_solver
                .solve_flop(
                    &board,
                    &oop,
                    &ip,
                    pot,
                    stack,
                    acting,
                    oop_s.committed_street,
                    ip_s.committed_street,
                    checks,
                    raises,
                    Some(hero),
                    state.rake_pct,
                    state.rake_cap,
                    rnr.p,
                    rnr.facing.as_ref(),
                    rnr.unopened.as_ref(),
                    Some(state.time_budget_ms.max(1) as u64),
                    "router",
                )
                .map(|(res, iso_key, hit)| {
                    flop_meta = Some((iso_key, hit));
                    res
                })
        }
        .map_err(PoketextError::Other)?;
        let (strategy, action_evs) = solved
            .combo_decision(hero)
            .map_err(|e| PoketextError::Other(anyhow::anyhow!(e)))?;
        let chosen = self.sample(&strategy);
        let target = solved
            .root_actions
            .iter()
            .find(|(label, _)| *label == chosen)
            .map(|(_, amount)| *amount)
            .unwrap_or(0.0);
        let (recommended_action, amount) = self.action_for(&chosen, target, state);
        let mut meta = Map::new();
        meta.insert("node_key".into(), json!(classify_node_key(state)));
        meta.insert("oop_combos".into(), json!(solved.oop_combos.len()));
        meta.insert("ip_combos".into(), json!(solved.ip_combos.len()));
        meta.insert(
            "pot_before_street".into(),
            json!((pot * 10000.0).round() / 10000.0),
        );
        meta.insert(
            "gto_safety_exploitability_pct".into(),
            match solved.gto_safety_exploitability_pct {
                Some(v) => json!((v * 10000.0).round() / 10000.0),
                None => Value::Null,
            },
        );
        if let Some((iso_key, hit)) = flop_meta {
            meta.insert("isomorphic_flop".into(), json!(iso_key));
            meta.insert("cache_hit".into(), json!(hit));
        }
        meta.insert("rnr_nodes_modeled".into(), json!(solved.rnr_nodes_modeled));
        meta.insert("range_conditioned".into(), json!(range_conditioned));
        meta.extend(rnr.metadata.clone());
        meta.insert("rnr_active".into(), json!(solved.rnr_p > 1e-6));
        meta.insert(
            "rnr_p".into(),
            json!((solved.rnr_p * 10000.0).round() / 10000.0),
        );
        Ok(DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action,
            amount,
            strategy,
            action_evs,
            engine_tier: if state.street == Street::River {
                "dcfr_river_solver"
            } else if state.street == Street::Turn {
                "dcfr_turn_solver"
            } else {
                "dcfr_flop_solver"
            }
            .into(),
            exploitability_pct_pot: Some(solved.exploitability_pct_pot),
            iterations: solved.iterations_run as i64,
            latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
            metadata: meta,
        })
    }
    fn fallback(
        &self,
        state: &GameState,
        t0: Instant,
        rnr: &RnrInfo,
    ) -> CoreResult<DecisionResponse> {
        let hole = [
            card_from_str(&state.hole_cards[0])
                .map_err(|e| PoketextError::InvalidInput(e.to_string()))?,
            card_from_str(&state.hole_cards[1])
                .map_err(|e| PoketextError::InvalidInput(e.to_string()))?,
        ];
        let board: Vec<_> = state
            .board
            .iter()
            .map(|x| card_from_str(x))
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| PoketextError::InvalidInput(e.to_string()))?;
        let num_opps = state.active_seats().len().saturating_sub(1).max(1);
        let opp_combos = if num_opps == 1 {
            let dead: std::collections::HashSet<u8> = board.iter().copied().collect();
            let (oop_r, ip_r, _) = self
                .preflop_engine
                .lock()
                .estimate_postflop_hu_ranges(state, &dead)
                .map_err(PoketextError::Other)?;
            let opp_r = if state.hero_is_in_position() {
                oop_r
            } else {
                ip_r
            };
            Some(opp_r.normalized_items())
        } else {
            None
        };
        let eq = estimate_equity(
            (hole[0], hole[1]),
            &board,
            opp_combos.as_deref(),
            num_opps,
            self.equity_samples,
            &mut self.state.lock().rng,
        );
        let pot = state.pot().max(state.big_blind);
        let tc = state.to_call();
        let pos_bonus = if state.hero_is_in_position() {
            0.03
        } else {
            0.0
        };
        let eff_eq = (eq + pos_bonus).min(0.99);
        let can_raise = state
            .legal_actions
            .iter()
            .any(|la| la.action.is_aggressive());
        let round4 = |v: f64| (v * 10000.0).round() / 10000.0;
        let hero_committed = state
            .seat(state.hero_seat)
            .map(|s| s.committed_street)
            .unwrap_or(0.0);

        let (strat, evs, mut target_amt) = if tc > 0.0 {
            let pot_odds = tc / (pot + tc);
            let ev_call = eff_eq * (pot + tc) - tc;
            let ev_raise = (eff_eq - 0.55) * (pot + 2.0 * tc);
            let mut s = Vec::new();
            if eff_eq >= 0.72 && can_raise {
                s.push(("raise".into(), 0.65));
                s.push(("call".into(), 0.35));
            } else if eff_eq >= pot_odds + 0.04 {
                let p_r = if can_raise && eff_eq >= 0.52 {
                    0.12
                } else {
                    0.0
                };
                s.push(("call".into(), 1.0 - p_r));
                if p_r > 0.0 {
                    s.push(("raise".into(), p_r));
                }
            } else if eff_eq >= pot_odds - 0.04 {
                let p_c = ((eff_eq - (pot_odds - 0.04)) / 0.08).clamp(0.0, 1.0);
                s.push(("call".into(), p_c));
                s.push(("fold".into(), 1.0 - p_c));
            } else {
                let p_bluff = if can_raise && state.street != Street::River && eff_eq >= 0.22 {
                    0.08
                } else {
                    0.0
                };
                s.push(("fold".into(), 1.0 - p_bluff));
                if p_bluff > 0.0 {
                    s.push(("raise".into(), p_bluff));
                }
            }
            let e = vec![
                ("fold".into(), 0.0),
                ("call".into(), round4(ev_call)),
                ("raise".into(), round4(ev_raise)),
            ];
            let target = state.current_bet() + tc.max(0.75 * (pot + tc));
            (s, e, target)
        } else {
            let ev_check = eff_eq * pot;
            let ev_bet_small = (eff_eq - 0.45) * pot * 1.15;
            let ev_bet_big = (eff_eq - 0.58) * pot * 1.45;
            let (s, target) = if !can_raise {
                (vec![("check".into(), 1.0)], 0.0)
            } else if eff_eq >= 0.68 {
                (
                    vec![
                        ("bet_75p".into(), 0.55),
                        ("bet_33p".into(), 0.25),
                        ("check".into(), 0.20),
                    ],
                    hero_committed + 0.75 * pot,
                )
            } else if eff_eq >= 0.52 {
                (
                    vec![("bet_33p".into(), 0.50), ("check".into(), 0.50)],
                    hero_committed + 0.33 * pot,
                )
            } else if eff_eq <= 0.30 && state.street != Street::River {
                (
                    vec![("bet_75p".into(), 0.25), ("check".into(), 0.75)],
                    hero_committed + 0.75 * pot,
                )
            } else {
                (
                    vec![("check".into(), 0.85), ("bet_33p".into(), 0.15)],
                    hero_committed + 0.33 * pot,
                )
            };
            let e = vec![
                ("check".into(), round4(ev_check)),
                ("bet_33p".into(), round4(ev_bet_small)),
                ("bet_75p".into(), round4(ev_bet_big)),
            ];
            (s, e, target)
        };

        let chosen = self.sample(&strat);
        if chosen == "bet_33p" {
            target_amt = hero_committed + 0.33 * pot;
        } else if chosen == "bet_75p" {
            target_amt = hero_committed + 0.75 * pot;
        }
        let (recommended_action, amount) = self.action_for(&chosen, target_amt, state);
        let tier = if num_opps > 1 {
            "multiway_fallback"
        } else {
            "baseline_fallback"
        };
        let mut meta = Map::new();
        meta.insert("estimated_equity".into(), json!(round4(eq)));
        meta.insert("num_opponents".into(), json!(num_opps));
        meta.extend(rnr.metadata.clone());
        Ok(DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action,
            amount,
            strategy: strat,
            action_evs: evs,
            engine_tier: tier.into(),
            exploitability_pct_pot: None,
            iterations: self.equity_samples as i64,
            latency_ms: t0.elapsed().as_secs_f64() * 1000.0,
            metadata: meta,
        })
    }
}
/// Clamp a target commitment into `[min, max]` without `f64::clamp`'s panics: client-supplied
/// legal actions can carry `min > max` or NaN bounds, and a solver/table target can be NaN.
/// A NaN target falls back to the minimum legal size.
fn legal_amount(target: f64, min: f64, max: f64) -> f64 {
    let lo = if min.is_finite() { min } else { 0.0 };
    let hi = if max.is_finite() { max.max(lo) } else { lo };
    if target.is_nan() {
        lo
    } else {
        target.max(lo).min(hi)
    }
}

impl Decider for HybridDecisionRouter {
    fn decide(&self, s: &GameState) -> CoreResult<DecisionResponse> {
        s.validate()?;
        if s.legal_actions.is_empty() {
            return Err(PoketextError::InvalidInput(format!(
                "No legal actions provided for hand {}",
                s.hand_id
            )));
        }
        let t0 = Instant::now();
        let rnr = self.query_rnr(s);
        let d = if s.street == Street::Preflop {
            self.preflop(s, t0, &rnr)?
        } else if s.is_heads_up_postflop()
            && (self.enable_depth_limited_postflop
                || (s.street != Street::River && self.external_backend.is_available()))
        {
            self.postflop(s, t0, &rnr)?
        } else {
            self.fallback(s, t0, &rnr)?
        };
        let mut st = self.state.lock();
        st.metrics.total_requests += 1;
        *st.metrics
            .tier_counts
            .entry(d.engine_tier.clone())
            .or_default() += 1;
        if d.metadata.get("rnr_active").and_then(Value::as_bool) == Some(true) {
            st.metrics.rnr_activations += 1
        }
        if let Some(v) = d.exploitability_pct_pot {
            match s.street {
                Street::River => st.metrics.river_exploitabilities.push(v),
                Street::Turn => st.metrics.turn_exploitabilities.push(v),
                Street::Flop => st.metrics.flop_exploitabilities.push(v),
                Street::Preflop => {}
            }
        }
        st.metrics.latencies_ms.push(d.latency_ms);
        drop(st);
        if let Some(path) = &self.telemetry_log_path {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(anyhow::Error::from)?;
            serde_json::to_writer(&mut file, &d.to_value()).map_err(anyhow::Error::from)?;
            file.write_all(b"\n").map_err(anyhow::Error::from)?;
        }
        Ok(d)
    }
    fn opponent_model(&self) -> Option<Arc<dyn OpponentModel>> {
        self.opponent_modeler.clone()
    }
    fn metrics_summary(&self) -> Value {
        self.metrics()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::schema::{LegalAction, SeatState};

    struct StubModel;
    impl OpponentModel for StubModel {
        fn get_rnr_guidance(&self, _player_id: &str, node_key: &str) -> Value {
            json!({"node_key":node_key,"rnr_p":0.4,"villain_posterior":{"fold":0.9,"call":0.1},"dominant_archetype":"nit","confidence_gap":0.2,"drift_alert":false,"reason":"sample guidance"})
        }
        fn get_profile(&self, player_id: &str) -> Value {
            json!({"player_id":player_id})
        }
    }

    #[test]
    fn decider_exposes_preflop_output_and_rnr_metadata() {
        let mut router = HybridDecisionRouter::with_config(
            RiverSolverConfig::default(),
            PostflopDepthLimitedConfig::default(),
            "argmax",
            11,
            20,
        );
        router.enable_rnr = true;
        router.opponent_modeler = Some(Arc::new(StubModel));
        let seats = vec![
            poketext_core::schema::SeatState::new(0, "villain", 99.0),
            SeatState::new(1, "hero", 99.5),
        ];
        let mut state = GameState::new(
            "router-test",
            Street::Preflop,
            1,
            1,
            ["As".into(), "Ah".into()],
            vec![],
            seats,
        );
        state.legal_actions = vec![
            poketext_core::schema::LegalAction::new(ActionType::Fold, 0.0, 0.0),
            LegalAction::new(ActionType::Call, 0.5, 0.5),
            LegalAction::new(ActionType::Raise, 2.0, 99.5),
        ];
        let response = router.decide(&state).unwrap();
        assert_eq!(response.engine_tier, "preflop_lookup");
        assert_eq!(response.metadata["rnr_active"], true);
        assert_eq!(response.metadata["rnr_p"], 0.4);
        assert_eq!(response.recommended_action, ActionType::Raise);
        assert!(router.opponent_model().is_some());
        assert_eq!(router.metrics()["total_requests"], 1);
    }

    #[test]
    fn acpc_river_routes_through_dcfr_and_formats_response() {
        let line = "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h";
        let state = crate::acpc::parse_acpc_matchstate_default(line).unwrap();
        let river = RiverSolverConfig {
            iterations: 80,
            max_combos_per_side: 80,
            ..Default::default()
        };
        let router = HybridDecisionRouter::with_config(
            river,
            PostflopDepthLimitedConfig::default(),
            "argmax",
            77,
            20,
        );
        let decision = router.decide(&state).unwrap();
        assert_eq!(decision.engine_tier, "dcfr_river_solver");
        assert!(decision.metadata["oop_combos"].as_u64().unwrap() > 0);
        assert!(decision.metadata["ip_combos"].as_u64().unwrap() > 0);
        assert!(crate::acpc::format_acpc_response(line, &state, &decision)
            .starts_with(&format!("{line}:")));
    }

    #[test]
    fn postflop_metadata_and_multiway_fallback_match_python_parity() {
        let router = HybridDecisionRouter::with_config(
            RiverSolverConfig::default(),
            PostflopDepthLimitedConfig {
                flop_iterations: 40,
                flop_runouts: 40,
                max_combos_per_side: 40,
                ..Default::default()
            },
            "mixed",
            42,
            80,
        );
        // 1. Flop HU exposes isomorphic_flop, cache_hit, oop_combos, ip_combos.
        let hu_seats = vec![
            SeatState {
                seat: 0,
                player_id: "villain".into(),
                stack: 97.5,
                committed_street: 0.0,
                committed_total: 2.5,
                in_hand: true,
                all_in: false,
            },
            SeatState {
                seat: 1,
                player_id: "hero".into(),
                stack: 97.5,
                committed_street: 0.0,
                committed_total: 2.5,
                in_hand: true,
                all_in: false,
            },
        ];
        let mut flop_hu = GameState::new(
            "meta-flop",
            Street::Flop,
            1,
            1,
            ["As".into(), "Kd".into()],
            vec!["Ah".into(), "7c".into(), "2d".into()],
            hu_seats,
        );
        flop_hu.legal_actions = vec![
            LegalAction::new(ActionType::Check, 0.0, 0.0),
            LegalAction::new(ActionType::Bet, 1.0, 97.5),
        ];
        let r1 = router.decide(&flop_hu).unwrap();
        assert!(r1.metadata["oop_combos"].as_u64().unwrap() > 0);
        assert!(r1.metadata["ip_combos"].as_u64().unwrap() > 0);
        assert!(r1.metadata["isomorphic_flop"].is_string());
        assert_eq!(r1.metadata["cache_hit"], json!(false));
        assert!(r1.metadata.contains_key("gto_safety_exploitability_pct"));

        // 2. 3-way multiway pot uses mixed strategy + estimated_equity + num_opponents.
        let mw_seats = vec![
            SeatState {
                seat: 0,
                player_id: "v1".into(),
                stack: 95.0,
                committed_street: 0.0,
                committed_total: 5.0,
                in_hand: true,
                all_in: false,
            },
            SeatState {
                seat: 1,
                player_id: "v2".into(),
                stack: 95.0,
                committed_street: 0.0,
                committed_total: 5.0,
                in_hand: true,
                all_in: false,
            },
            SeatState {
                seat: 2,
                player_id: "hero".into(),
                stack: 95.0,
                committed_street: 0.0,
                committed_total: 5.0,
                in_hand: true,
                all_in: false,
            },
        ];
        let mut mw = GameState::new(
            "mw-flop",
            Street::Flop,
            2,
            2,
            ["As".into(), "Ah".into()],
            vec!["Ac".into(), "Kd".into(), "7c".into()],
            mw_seats,
        );
        mw.legal_actions = vec![
            LegalAction::new(ActionType::Check, 0.0, 0.0),
            LegalAction::new(ActionType::Bet, 1.0, 95.0),
        ];
        let r_mw = router.decide(&mw).unwrap();
        assert_eq!(r_mw.engine_tier, "multiway_fallback");
        assert_eq!(r_mw.metadata["num_opponents"], json!(2));
        assert!(r_mw.metadata["estimated_equity"].as_f64().unwrap() > 0.8);
        assert!(
            r_mw.strategy.len() >= 2,
            "multiway strategy should mix actions"
        );
        let sum: f64 = r_mw.strategy.iter().map(|(_, p)| *p).sum();
        assert!((sum - 1.0).abs() < 1e-6);
    }
}
