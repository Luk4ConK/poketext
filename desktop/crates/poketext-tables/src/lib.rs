//! poketext-tables — interactive tables and the evaluation arena (see desktop/PORTING.md).
//!
//! Ports `server/table_session.py`, `server/custom_table.py` and `evaluation/{stats,baselines,
//! match_runner}.py`. Depends only on the frozen `poketext-core` contracts: the router is any
//! `Arc<dyn Decider>`, persistence any `Arc<dyn HandStore>`, profiles any `Arc<dyn OpponentModel>`.
//! Both managers are `Send + Sync` (state behind one `parking_lot::Mutex`), so the app can share
//! them across threads; no external router lock is needed (Python's `router_lock` is implied by
//! the manager mutex, but decisions of different managers may run concurrently).
//!
//! RNG streams differ from CPython (`StdRng` seeded with the same seeds), so dealt cards differ.
//!
//! # Python -> Rust mapping (for the API agent)
//!
//! Errors: Python `KeyError` (unknown session, missing `session_id`/`seat` in a body) ->
//! `PoketextError::NotFound` (404); `ValueError` and coercion errors -> `InvalidInput` (400);
//! DB/IO failures -> `Other` (500). Every manager method returns the exact Python JSON (`Value`).
//!
//! ## `server/api.py` construction
//! ```text
//! InteractiveTableManager(ai_router, advisor_router, db, seed=2026)
//!   -> InteractiveTableManager::new(ai, Some(advisor), db, 2026)
//! CustomTableManager(ai_router, advisor_router, db, opponent_modeler, seed=2026)
//!   -> CustomTableManager::new(ai, Some(advisor), opponent_model, db, 2026)   // study: seed 4242
//! ```
//! (`opponent_model: None` falls back to `ai.opponent_model()`, like Python.)
//!
//! ## HU table (`/v1/table/*`)
//! ```text
//! POST /v1/table/new     table_manager.start_hand(...)        -> start_hand(StartHandOptions::from_payload(&body)?)
//! POST /v1/table/action  table_manager.apply_human_action(..) -> apply_human_action_payload(&body)
//!                                                                (or apply_human_action(sid, action, amount, advisor))
//! ```
//! api.py maps every error of these two routes to 400 with the prefixes
//! "Failed to start hand: " / "Action rejected: ".
//!
//! ## Custom tables (`/v1/custom-table/*`)
//! ```text
//! GET  /v1/custom-table/presets  {"presets": list_presets()}
//! GET  /v1/custom-table/sessions {"sessions": list_sessions()}
//! GET  /v1/custom-table/<sid>    get_session(sid)
//! POST /v1/custom-table/<route>  dispatch(route, &body)   // create, next-hand, action, step, options,
//!                                 // live-patch, undo, cards, showdown, players/{add,remove,sit-out,
//!                                 // rebuy,swap,update}; unknown route -> NotFound "Unknown route: ..."
//! ```
//! Typed equivalents: `create_table`, `next_hand`, `apply_action`, `step_simulation`,
//! `update_options`, `live_patch`, `undo`, `set_cards`, `resolve_showdown`, `add_player`,
//! `remove_player`, `set_sit_out`, `rebuy_player`, `swap_player`, `update_player`.
//! Study service: `manager.sessions.pop(sid, None)` -> `remove_session(sid)`.
//!
//! ## Evaluation (`/v1/benchmarks/run`)
//! ```text
//! _make_opponent(kind, seed)            -> baselines::make_opponent(kind, seed)?
//! RouterAgent(router, agent_name=...)   -> RouterAgent::new(arc_decider, name)
//! TightAggressiveBaseline(seed, n)      -> HeuristicBaseline::tight_aggressive(seed, n)   (101, 120)
//! LooseAggressiveBaseline(seed, n)      -> HeuristicBaseline::loose_aggressive(seed, n)   (202, 120)
//! CallingStationBaseline(seed, n)       -> HeuristicBaseline::calling_station(seed, n)    (303, 100)
//! NitBaseline(seed, n)                  -> HeuristicBaseline::nit(seed, n)                (355, 100)
//! NonStationaryTiltBaseline(sw, seed, n)-> NonStationaryTiltBaseline::new(sw, seed, n)    (60, 505, 100)
//! RandomLegalBaseline(seed)             -> RandomLegalBaseline::new(seed)                 (404)
//! MatchConfig(...)                      -> MatchConfig { .., ..Default::default() }
//! run_duplicate_match(h, v, cfg, db)    -> run_duplicate_match(&mut *h, &mut *v, &cfg, db)? -> (MatchSummary, Vec<HandOutcome>)
//! summary.to_dict() / outcome.to_dict() -> .to_value()
//! summarize_match / hands_required_for_significance -> stats::{summarize_match, hands_required_for_significance}
//! ```
//! `rnr_router.metrics.rnr_activations` is not part of the core contract: read it from
//! `Decider::metrics_summary()` in the app.

#![recursion_limit = "512"]

pub mod baselines;
pub mod custom_table;
pub(crate) mod fast_eval;
pub mod match_runner;
pub mod stats;
pub mod table_session;
pub mod util;

pub use baselines::{
    make_opponent, HeuristicBaseline, NonStationaryTiltBaseline, PokerAgent, RandomLegalBaseline, RouterAgent,
};
pub use custom_table::{CustomTableManager, CustomTableSession, CUSTOM_PRESETS, VALID_CONTROLLERS};
pub use match_runner::{run_duplicate_match, run_duplicate_match_audited, HuHandAudit, MatchConfig};
pub use stats::{hands_required_for_significance, summarize_match, HandOutcome, MatchSummary, MetricEstimate};
pub use table_session::{InteractiveHandSession, InteractiveTableManager, StartHandOptions};

#[cfg(test)]
mod send_sync {
    fn assert_send_sync<T: Send + Sync>() {}
    #[test]
    fn managers_are_send_sync() {
        assert_send_sync::<super::CustomTableManager>();
        assert_send_sync::<super::InteractiveTableManager>();
    }
}
