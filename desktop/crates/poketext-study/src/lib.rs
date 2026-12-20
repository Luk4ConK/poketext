//! Post-session study tools and hand-history parser for Poketext Desktop.
//!
//! # Python -> Rust mapping
//!
//! | Python module / symbol | Rust module / symbol | Notes |
//! |---|---|---|
//! | `poketext.history.parser` | [`history::parser`] | Pure PokerStars & GGPoker NLHE cash hand-history parser |
//! | `HandHistoryParseError` | [`history::parser::HandHistoryParseError`] | Converts to `PoketextError::InvalidInput` |
//! | `HHSeat`, `HHPost`, `HHAction`, `ParsedHand` | [`history::parser::HHSeat`], [`history::parser::HHPost`], [`history::parser::HHAction`], [`history::parser::ParsedHand`] | `Serialize`/`Deserialize` with identical JSON keys |
//! | `split_hands`, `parse_hand`, `parse_hand_histories` | [`history::parser::split_hands`], [`history::parser::parse_hand`], [`history::parser::parse_hand_histories`] | Error dicts returned as `serde_json::Value` (`index`, `hand_id`, `error`) |
//! | `parse_amount`, `normalize_card` | [`history::parser::parse_amount`], [`history::parser::normalize_card`] | Currency/separator & card normalization helpers |
//! | `poketext.study.replay` | [`study::replay`] | Reconstruct legal street actions from visible bets |
//! | `ReplayError`, `forced_bets`, `reconstruct_street_actions`, `seat_label` | [`study::replay::ReplayError`], [`study::replay::forced_bets`], [`study::replay::reconstruct_street_actions`], [`study::replay::seat_label`] | Inputs/outputs match Python dicts via `serde_json::Value` |
//! | `poketext.study.compare` | [`study::compare`] | Compare hero action against RTA strategy & EVs |
//! | `HERO_ACTIONS`, `VERDICT_LABELS`, `classify_hero_action`, `compare_with_strategy` | [`study::compare::HERO_ACTIONS`], [`study::compare::verdict_label`], [`study::compare::classify_hero_action`], [`study::compare::compare_with_strategy`] | Exact verdict thresholds, labels, and EV-loss rounding |
//! | `poketext.study.service` (pure helpers) | [`study::service_helpers`] | Pure helpers; `StudyError` converts to/from `PoketextError` (`status` = HTTP code, 503 = no db, 422 = no RTA advice) |
//! | `StudyError`, `build_create_payload`, `spot_snapshot`, `evaluate_decision`, `review_record`, `street_is_postflop` | [`study::service_helpers::StudyError`], [`study::service_helpers::build_create_payload`], [`study::service_helpers::spot_snapshot`], [`study::service_helpers::evaluate_decision`], [`study::service_helpers::review_record`], [`study::service_helpers::street_is_postflop`] | Pure JSON-to-JSON helpers with identical keys & status codes |
//! | `StudyService(manager, db, lock)` | [`study::service::StudyService`] | `StudyService::with_decider(ai, advisor, opponent_model, db)` builds the private `CustomTableManager` (seed 4242, `db` as `HandStore`); `StudyService::new(manager, db)` wraps your own; `.with_lock(arc)` shares the router lock |
//! | `replay_to_decision`, `review_spot`, `list_reviews`, `delete_review` | `StudyService::{replay_to_decision, review_spot, list_reviews, delete_review}` | Same JSON in/out; errors are `StudyError` (`.status`, `.message`) |
//! | `poketext.history.importer` | [`history::importer`] | `import_hand_histories(&svc, &payload)`, `replay_hand(&svc, &hand, &ImportOptions)`, `HandReplayError`, `MAX_CHUNK` |
//!
//! ## `server/api.py` routes (study + history)
//! ```text
//! GET  /v1/study/reviews?limit=&source=  svc.list_reviews_query(limit_opt, source_opt)   // clamps 1..=500, 400 on bad int
//! POST /v1/study/review                  svc.review_from_payload(&body)                 // validates draft/hero_action, truncates source/source_ref/notes
//! POST /v1/study/reviews/delete          svc.delete_from_payload(&body)                 // {"deleted": bool}
//! POST /v1/history/import                history::importer::import_hand_histories(&svc, &body)
//! any of the three POSTs                 svc.handle_post(path, &body)                   // dispatcher == _handle_study (404 "Unknown route: ...")
//! error answer                           HTTP err.status, body study::service::error_body(&err)  // {"error": msg}
//! ```
//! Body that is not a JSON object -> answer `400 {"error": "JSON inválido: ..."}` in the router, like api.py.
//! Without a database every route answers 503 (`"El servidor no tiene base de datos: inicialo con --db."`).
//! The service serialises replays with its own mutex; blocking work: call it from a worker thread.
//! Known deviation: when several players tie for the biggest `collected` amount the importer picks
//! the first in alphabetical order (Python: first in history order).

pub mod history;
pub mod study;
