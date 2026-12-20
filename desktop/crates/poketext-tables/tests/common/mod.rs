//! Deterministic test doubles for the core contracts.
#![allow(dead_code)]

use std::sync::Arc;

use parking_lot::Mutex;
use poketext_core::cards::{card_from_str, estimate_equity, seeded_rng};
use poketext_core::schema::{ActionType, DecisionResponse, GameState, Street};
use poketext_core::{Decider, HandRecord, HandStore, OpponentModel, Result, TableRecord};
use poketext_tables::baselines::preflop_strength_score;
use rand::rngs::StdRng;
use serde_json::{json, Map, Value};

/// Equity-threshold decider: folds weak hands facing a bet, calls with pot odds,
/// bets/raises strong hands. `engine_tier` = "stub_<street>".
pub struct StubDecider {
    rng: Mutex<StdRng>,
    pub samples: usize,
}

impl StubDecider {
    pub fn new(seed: u64) -> Self {
        Self { rng: Mutex::new(seeded_rng(seed)), samples: 60 }
    }
}

impl Decider for StubDecider {
    fn decide(&self, state: &GameState) -> Result<DecisionResponse> {
        let c1 = card_from_str(&state.hole_cards[0])?;
        let c2 = card_from_str(&state.hole_cards[1])?;
        let strength = if state.street == Street::Preflop {
            preflop_strength_score(c1, c2)
        } else {
            let board: Vec<u8> = state.board.iter().map(|c| card_from_str(c)).collect::<Result<_>>()?;
            let n_opp = state.active_seats().len().saturating_sub(1).max(1);
            estimate_equity((c1, c2), &board, None, n_opp, self.samples, &mut *self.rng.lock())
        };
        let to_call = state.to_call();
        let pot = state.pot().max(state.big_blind);
        let get = |a: ActionType| state.legal_actions.iter().find(|l| l.action == a);
        let aggro = get(ActionType::Raise).or_else(|| get(ActionType::Bet));
        let (act, amount) = if let Some(la) = aggro.filter(|_| strength > 0.82) {
            (la.action, (state.current_bet() + 0.75 * pot).clamp(la.min_amount, la.max_amount))
        } else if to_call > 1e-9 {
            let odds = to_call / (pot + to_call);
            let need = if state.street == Street::Preflop { 0.55 } else { odds };
            if strength >= need {
                (ActionType::Call, get(ActionType::Call).map(|l| l.min_amount).unwrap_or(0.0))
            } else {
                (ActionType::Fold, 0.0)
            }
        } else {
            (ActionType::Check, 0.0)
        };
        Ok(DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action: act,
            amount,
            strategy: vec![(act.as_str().to_string(), 1.0)],
            action_evs: vec![(act.as_str().to_string(), 0.0)],
            engine_tier: format!("stub_{}", state.street.as_str()),
            exploitability_pct_pot: None,
            iterations: 1,
            latency_ms: 0.5,
            metadata: Map::new(),
        })
    }
}

/// In-memory `HandStore` that keeps every record.
#[derive(Default)]
pub struct MemoryStore {
    pub tables: Mutex<Vec<TableRecord>>,
    pub hands: Mutex<Vec<HandRecord>>,
}

impl HandStore for MemoryStore {
    fn upsert_table(&self, rec: &TableRecord) -> Result<()> {
        let mut t = self.tables.lock();
        t.retain(|x| x.table_id != rec.table_id);
        t.push(rec.clone());
        Ok(())
    }
    fn record_hand(&self, rec: &HandRecord) -> Result<()> {
        self.hands.lock().push(rec.clone());
        Ok(())
    }
}

impl MemoryStore {
    /// Hands in which `player_id` acted or showed down (≈ Python `get_player_snapshot` hands_played).
    pub fn hands_played(&self, player_id: &str) -> usize {
        self.hands
            .lock()
            .iter()
            .filter(|h| {
                h.actions.iter().any(|a| a["player_id"] == player_id)
                    || h.showdowns.as_ref().map(|s| s.iter().any(|x| x["player_id"] == player_id)).unwrap_or(false)
            })
            .count()
    }
}

/// Profile stub with the Python `OpponentProfile.to_dict()` keys used by the table.
pub struct StubModel;

impl OpponentModel for StubModel {
    fn get_rnr_guidance(&self, _player_id: &str, _node_key: &str) -> Value {
        json!({})
    }
    fn get_profile(&self, player_id: &str) -> Value {
        json!({
            "player_id": player_id,
            "hands_played": 7,
            "dominant_archetype": "tag",
            "hud_stats": {"vpip": 0.23456, "pfr": 0.1871},
            "drift_alert": null,
        })
    }
}

pub fn stub() -> Arc<dyn Decider> {
    Arc::new(StubDecider::new(2026))
}
