//! Shared foundation for the Poketext desktop app: card evaluation, protocol
//! schema and the cross-crate contracts (traits) every other crate codes against.
//!
//! Contracts here are FROZEN for parallel work: change them only through the
//! director (see desktop/PORTING.md).

pub mod cards;
pub mod error;
pub mod schema;

pub use error::{PoketextError, Result};

use serde_json::Value;
use std::sync::Arc;

/// Anything that turns a `GameState` into a decision (Python `HybridDecisionRouter.decide`).
/// Implementations use interior mutability (RNG, metrics) so they can be shared via `Arc`.
pub trait Decider: Send + Sync {
    fn decide(&self, state: &schema::GameState) -> Result<schema::DecisionResponse>;

    /// The opponent model attached to this decider, if any (Python `router.opponent_modeler`).
    fn opponent_model(&self) -> Option<Arc<dyn OpponentModel>> {
        None
    }

    /// Router telemetry summary (Python `router.metrics.summary()`), for `/v1/metrics`.
    fn metrics_summary(&self) -> Value {
        Value::Object(Default::default())
    }
}

/// Bayesian opponent modeler as seen by consumers (Python `HierarchicalOpponentModeler`).
/// Return values are the exact JSON dicts the Python code returns.
pub trait OpponentModel: Send + Sync {
    /// Python `get_rnr_guidance(player_id, node_key)`.
    fn get_rnr_guidance(&self, player_id: &str, node_key: &str) -> Value;
    /// Python `get_profile(player_id)`.
    fn get_profile(&self, player_id: &str) -> Value;
}

/// Arguments of Python `PoketextDB.upsert_table(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRecord {
    pub table_id: String,
    pub game_type: String,
    pub small_blind: f64,
    pub big_blind: f64,
    pub ante: f64,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub no_flop_no_drop: bool,
}

/// Arguments of Python `PoketextDB.record_hand(...)`.
/// `actions` / `showdowns` hold the exact dicts the Python callers build.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HandRecord {
    pub hand_id: String,
    pub table_id: String,
    pub deal_id: i64,
    pub board: Vec<String>,
    pub pot_bb: f64,
    pub rake_bb: f64,
    pub final_street: String,
    pub went_to_showdown: bool,
    pub hero_id: String,
    pub villain_id: String,
    pub hero_net_bb: f64,
    pub all_in_ev_bb: f64,
    pub aivat_net_bb: f64,
    pub actions: Vec<Value>,
    pub showdowns: Option<Vec<Value>>,
    pub saw_flop_players: Option<Vec<String>>,
    pub won_showdown_players: Option<Vec<String>>,
}

/// Hand persistence as seen by tables / match runner (implemented by poketext-storage).
pub trait HandStore: Send + Sync {
    fn upsert_table(&self, rec: &TableRecord) -> Result<()>;
    fn record_hand(&self, rec: &HandRecord) -> Result<()>;
}
