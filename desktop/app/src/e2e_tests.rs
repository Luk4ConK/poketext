//! Real-engine end-to-end integration tests for `poketext-desktop`.
//!
//! Every test drives the in-process route table (`api::route` / `api::route_raw`, the same entry
//! points the WebView protocol uses) over the REAL `HybridDecisionRouter`, `PoketextDb`,
//! `OpponentModeler`, `InteractiveTableManager`, `CustomTableManager`, `StudyService`,
//! `import_hand_histories`, `heavy::solve_spot` and `heavy::run_benchmark`, each on its own
//! temporary SQLite database. Invariants are the ones of the Python spec
//! (`src/poketext/server/*.py`), not of the Rust implementation.

use crate::api::{route, route_raw, AppState, NativeServices};
use poketext_core::{HandRecord, TableRecord};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

/// The frontend, compiled in so the contract tests read exactly what the app ships.
const APP_JS: &str = include_str!("../ui/app.js");

struct TempEnv {
    dir: PathBuf,
    db_path: PathBuf,
    settings_path: PathBuf,
    services: Arc<NativeServices>,
    state: AppState,
}

impl TempEnv {
    fn new(tag: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("poketext_e2e_{tag}_{}_{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        let db_path = dir.join("poketext.db");
        let settings_path = dir.join("settings.json");
        let services = Arc::new(NativeServices::open(&db_path));
        let state = AppState {
            services: Arc::new(RwLock::new(services.clone())),
            settings_path: settings_path.clone(),
            screenshot_folder: Arc::new(Mutex::new(None)),
            database_path: Arc::new(Mutex::new(db_path.clone())),
        };
        Self { dir, db_path, settings_path, services, state }
    }

    fn get(&self, path: &str) -> (u16, Value) {
        self.get_q(path, "")
    }

    fn get_q(&self, path: &str, query: &str) -> (u16, Value) {
        let r = route(&self.state, "GET", path, query, Value::Null);
        (r.status, r.body)
    }

    /// POST through the raw-body transport exactly as the WebView sends it (`JSON.stringify`).
    fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.post_raw(path, &body.to_string())
    }

    fn post_raw(&self, path: &str, raw: &str) -> (u16, Value) {
        let r = route_raw(&self.state, "POST", path, "", raw.as_bytes());
        (r.status, r.body)
    }
}

impl Drop for TempEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn assert_keys(v: &Value, keys: &[&str], context: &str) {
    let obj = v.as_object().unwrap_or_else(|| panic!("{context}: not an object: {v}"));
    let missing: Vec<&&str> = keys.iter().filter(|k| !obj.contains_key(**k)).collect();
    assert!(missing.is_empty(), "{context}: missing keys {missing:?} in {v}");
}

fn f64_of(v: &Value, context: &str) -> f64 {
    let x = v.as_f64().unwrap_or_else(|| panic!("{context}: not a number: {v}"));
    assert!(x.is_finite(), "{context}: non-finite {x}");
    x
}

fn assert_finite_strategy(strat: &Value, context: &str) {
    let map = strat.as_object().unwrap_or_else(|| panic!("{context}: strategy is not an object: {strat}"));
    assert!(!map.is_empty(), "{context}: strategy is empty");
    let mut sum = 0.0;
    for (k, v) in map {
        let p = f64_of(v, &format!("{context}: prob {k}"));
        assert!((-1e-6..=1.0 + 1e-6).contains(&p), "{context}: invalid prob {p} for {k}");
        sum += p;
    }
    assert!((sum - 1.0).abs() < 0.02, "{context}: strategy sums to {sum} ({strat})");
}

/// Every `engine_tier` the backend emits must have a human label in the UI's
/// `ENGINE_TIER_LABELS` map (otherwise the pill shows the raw id).
fn ui_tier_labels() -> BTreeSet<String> {
    let start = APP_JS.find("const ENGINE_TIER_LABELS = {").expect("ENGINE_TIER_LABELS in app.js");
    let block = &APP_JS[start..start + APP_JS[start..].find("};").expect("end of ENGINE_TIER_LABELS")];
    block
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, _) = l.split_once(':')?;
            (!l.starts_with("//") && k.chars().all(|c| c.is_ascii_lowercase() || c == '_')).then(|| k.to_string())
        })
        .collect()
}

fn assert_tier_labeled(tier: &Value, context: &str) {
    let t = tier.as_str().unwrap_or_else(|| panic!("{context}: engine_tier missing"));
    assert!(ui_tier_labels().contains(t), "{context}: engine_tier '{t}' has no UI label in ENGINE_TIER_LABELS");
}

/// Validate an advisor decision. The advisor is the pure-GTO router (`enable_rnr = false`):
/// it never reports RNR and never even runs the opponent query, so `villain_id` is absent
/// (the main router adds `villain_id` on every heads-up postflop decision).
fn assert_valid_advisor(adv: &Value, legal_actions: &[Value], context: &str) {
    assert_keys(adv, &["hand_id", "recommended_action", "amount", "strategy", "action_evs", "engine_tier", "latency_ms", "metadata"], context);
    let reco = adv["recommended_action"].as_str().unwrap_or_else(|| panic!("{context}: no recommended_action"));
    let legal = legal_actions.iter().find(|la| la["action"] == reco);
    let legal = legal.unwrap_or_else(|| panic!("{context}: advisor recommended '{reco}' not in legal actions {legal_actions:?}"));
    let amt = f64_of(&adv["amount"], &format!("{context}: amount"));
    if matches!(reco, "bet" | "raise" | "all_in") {
        let (lo, hi) = (f64_of(&legal["min_amount"], context), f64_of(&legal["max_amount"], context));
        assert!(amt >= lo - 1e-6 && amt <= hi + 1e-6, "{context}: amount {amt} outside [{lo}, {hi}]");
    }
    assert!(f64_of(&adv["latency_ms"], context) >= 0.0);
    assert_finite_strategy(&adv["strategy"], context);
    assert_tier_labeled(&adv["engine_tier"], context);
    let meta = &adv["metadata"];
    assert_ne!(meta["rnr_active"], true, "{context}: advisor must stay pure GTO: {adv}");
    assert!(meta.get("villain_id").is_none(), "{context}: advisor ran the RNR opponent query (enable_rnr must be false): {meta}");
}

fn pick_passive(legals: &[Value]) -> (String, f64) {
    let pick = legals
        .iter()
        .find(|la| matches!(la["action"].as_str(), Some("check" | "call")))
        .unwrap_or(&legals[0]);
    (pick["action"].as_str().unwrap().to_string(), pick["min_amount"].as_f64().unwrap_or(0.0))
}

// =========================================================================
// 1. HU interactive table: lifecycle, chip/rake/payout invariants, RNR wiring, persistence
// =========================================================================
#[test]
fn e2e_hu_interactive_table_full_lifecycle_and_rnr_wiring() {
    let env = TempEnv::new("hu_table");

    // Wiring parity with cli.py/api.py: AI router adaptive (RNR on), advisor pure GTO.
    assert!(env.services.router.enable_rnr, "main router must have enable_rnr = true");
    assert!(!env.services.advisor_router.enable_rnr, "advisor router must have enable_rnr = false");
    assert_eq!(env.services.advisor_router.sampling_mode, "mixed");

    let (st, health) = env.get("/v1/health");
    assert_eq!(st, 200);
    assert_keys(&health, &["status", "version", "sampling_mode", "native_cpp_available", "rnr_enabled", "depth_limited_postflop",
        "external_backend", "external_backend_available", "db_connected", "vision_sdk_available", "vision", "flop_cache_hits", "flop_cache_misses"], "health");
    assert_eq!(health["rnr_enabled"], true);
    assert_eq!(health["db_connected"], true);
    let (_, m0) = env.get("/v1/metrics");
    let requests_before = m0["total_requests"].as_u64().unwrap();

    let hu_keys = ["session_id", "hand_number", "street", "finished", "human_id", "ai_id", "human_position", "ai_position", "human_cards",
        "ai_cards", "board", "pot_bb", "rake_pct", "rake_bb", "human_stack_bb", "ai_stack_bb", "human_committed_street_bb",
        "ai_committed_street_bb", "to_call_bb", "legal_actions", "actions", "winner_summary", "human_net_bb", "advisor_enabled", "advisor", "ai_last_telemetry"];

    let mut sid: Option<String> = None;
    let (mut ai_actions, mut ai_postflop_queries, mut advisor_postflop, mut hands) = (0usize, 0usize, 0usize, 0usize);
    for hand_idx in 1..=16u64 {
        let mut req = json!({"human_id": "E2E_Human", "starting_stack_bb": 100.0, "rake_pct": 0.05, "rake_cap_bb": 3.0, "advisor_enabled": true});
        if let Some(s) = &sid {
            req["session_id"] = json!(s);
        }
        let (st, mut tbl) = env.post("/v1/table/new", req);
        assert_eq!(st, 200, "hand {hand_idx} start failed: {tbl}");
        assert_keys(&tbl, &hu_keys, "table/new");
        assert_eq!(tbl["hand_number"], hand_idx, "session hand counter");
        let cur = tbl["session_id"].as_str().unwrap().to_string();
        if let Some(s) = &sid {
            assert_eq!(&cur, s, "session_id must be reused");
        }
        sid = Some(cur.clone());

        let mut guard = 0;
        loop {
            let ctx = format!("hu hand {hand_idx} step {guard}");
            // api.py: every hand restarts both players at starting_stack_bb and stacks shown are
            // before the payout, so stacks + pot always total 200bb (2-decimal rounding).
            let (h, a, pot) = (f64_of(&tbl["human_stack_bb"], &ctx), f64_of(&tbl["ai_stack_bb"], &ctx), f64_of(&tbl["pot_bb"], &ctx));
            assert!((h + a + pot - 200.0).abs() < 0.03, "{ctx}: chips not conserved h={h} a={a} pot={pot}");
            let street = tbl["street"].as_str().unwrap().to_string();
            let board_len = tbl["board"].as_array().unwrap().len();
            assert_eq!(board_len, match street.as_str() { "preflop" => 0, "flop" => 3, "turn" => 4, _ => 5 }, "{ctx}: board/street mismatch");
            if let Some(tel) = tbl["ai_last_telemetry"].as_object() {
                let tel = Value::Object(tel.clone());
                assert_finite_strategy(&tel["strategy"], &ctx);
                assert_tier_labeled(&tel["engine_tier"], &ctx);
                if tel["engine_tier"] != "preflop_lookup" {
                    // enable_rnr = true: the AI router queried the modeler about the human.
                    assert_eq!(tel["metadata"]["villain_id"], "E2E_Human", "{ctx}: AI postflop decision without RNR query: {tel}");
                    ai_postflop_queries += 1;
                }
            }
            if tbl["finished"] == true {
                break;
            }
            guard += 1;
            assert!(guard < 30, "{ctx}: hand did not finish");
            let legals = tbl["legal_actions"].as_array().expect("legal_actions").clone();
            assert!(!legals.is_empty(), "{ctx}: human to act without legal actions");
            if !tbl["advisor"].is_null() {
                assert_valid_advisor(&tbl["advisor"], &legals, &ctx);
                if street != "preflop" {
                    advisor_postflop += 1;
                }
            }
            let (act, amt) = pick_passive(&legals);
            let (ast, next) = env.post("/v1/table/action", json!({"session_id": cur, "action": act, "amount": amt, "advisor_enabled": true}));
            assert_eq!(ast, 200, "{ctx}: action rejected: {next}");
            tbl = next;
        }

        // Settlement (table_session.py::_finish_hand): rake only once a flop was dealt, 5% of the
        // called pot capped at 3bb; the human's payout is 0, the whole net pot or half of it.
        let (h, a, pot) = (tbl["human_stack_bb"].as_f64().unwrap(), tbl["ai_stack_bb"].as_f64().unwrap(), tbl["pot_bb"].as_f64().unwrap());
        let rake = f64_of(&tbl["rake_bb"], "rake_bb");
        let (ch, ca) = (100.0 - h, 100.0 - a);
        let expected_rake = if tbl["board"].as_array().unwrap().is_empty() { 0.0 } else { (2.0 * ch.min(ca) * 0.05).min(3.0) };
        assert!((rake - expected_rake).abs() < 0.003, "hand {hand_idx}: rake {rake} != expected {expected_rake}");
        let net_pot = pot - rake;
        let payout = f64_of(&tbl["human_net_bb"], "human_net_bb") + ch;
        assert!(
            [0.0, net_pot, net_pot / 2.0].iter().any(|p| (payout - p).abs() < 0.03),
            "hand {hand_idx}: human payout {payout} is not 0, {net_pot} or half (pot {pot}, rake {rake}): {}",
            tbl["winner_summary"]
        );
        assert!(tbl["winner_summary"].as_str().is_some_and(|s| !s.is_empty()));
        let shown = tbl["ai_cards"] != json!(["??", "??"]);
        assert!(!shown || tbl["board"].as_array().unwrap().len() == 5, "AI cards revealed without a showdown");
        let mut cards: Vec<Value> = tbl["human_cards"].as_array().unwrap().clone();
        cards.extend(tbl["board"].as_array().unwrap().iter().cloned());
        if shown {
            cards.extend(tbl["ai_cards"].as_array().unwrap().iter().cloned());
        }
        let distinct: BTreeSet<String> = cards.iter().map(|c| c.as_str().unwrap().to_string()).collect();
        assert_eq!(distinct.len(), cards.len(), "duplicate card dealt: {cards:?}");

        // Human is BTN = seat 1 (hole cards are [bb_cards, btn_cards]); every AI action is
        // exactly one main-router decision.
        let ai_seat = if tbl["human_position"] == "BTN/SB" { 0 } else { 1 };
        ai_actions += tbl["actions"].as_array().unwrap().iter().filter(|x| x["seat"] == ai_seat).count();
        hands += 1;
        if hand_idx >= 2 && ai_postflop_queries > 0 && advisor_postflop > 0 {
            break;
        }
    }
    assert!(ai_postflop_queries > 0, "no AI postflop decision observed in {hands} hands");
    assert!(advisor_postflop > 0, "no postflop advisor recommendation observed in {hands} hands");

    // Main-router metrics count exactly the AI decisions (the advisor has its own router).
    let (st, metrics) = env.get("/v1/metrics");
    assert_eq!(st, 200);
    assert_keys(&metrics, &["total_requests", "tier_counts", "rnr_activations", "latency_p50_ms", "latency_p95_ms",
        "avg_river_exploitability_pct_pot", "avg_turn_exploitability_pct_pot", "avg_flop_exploitability_pct_pot",
        "avg_postflop_exploitability_pct_pot", "flop_cache_hits", "flop_cache_misses", "native_cpp_available"], "metrics");
    assert_eq!(metrics["total_requests"].as_u64().unwrap() - requests_before, ai_actions as u64, "metrics vs AI actions: {metrics}");
    let tier_sum: u64 = metrics["tier_counts"].as_object().unwrap().values().map(|v| v.as_u64().unwrap()).sum();
    assert_eq!(tier_sum, metrics["total_requests"].as_u64().unwrap());
    for t in metrics["tier_counts"].as_object().unwrap().keys() {
        assert_tier_labeled(&json!(t), "metrics.tier_counts");
    }

    // Every finished hand is persisted: profiles, HUD rows and pool.
    let (st, players_body) = env.get("/v1/players");
    assert_eq!(st, 200);
    let players = players_body["players"].as_array().expect("players array");
    for pid in ["E2E_Human", "Poketext_RTA"] {
        let row = players.iter().find(|p| p["player_id"] == pid).unwrap_or_else(|| panic!("{pid} missing: {players_body}"));
        assert_keys(row, &["player_id", "hands_played", "dominant_archetype", "archetype_probs", "hud_stats", "drift_alert", "session_net_bb", "table_format"], "players row");
        assert_eq!(row["hands_played"].as_u64().unwrap(), hands as u64, "{pid} hands_played");
        assert_eq!(row["table_format"], "heads_up");
    }
    let (st, prof) = env.get("/v1/players/E2E_Human");
    assert_eq!(st, 200, "{prof}");
    assert_keys(&prof, &["player_id", "hands_played", "dominant_archetype", "archetype_probs", "archetype_confidence", "hud_stats",
        "node_posteriors", "sizing_tells", "drift_alert", "max_drift_score", "session_net_bb", "recent_net_bb_ewma", "avg_decision_ms", "big_pots_lost"], "profile");
    let arch_sum: f64 = prof["archetype_probs"].as_object().unwrap().values().map(|v| v.as_f64().unwrap()).sum();
    assert!((arch_sum - 1.0).abs() < 1e-3, "archetype_probs sum = {arch_sum}");
    let nodes = prof["node_posteriors"].as_object().expect("node_posteriors");
    assert_eq!(nodes.len(), 9, "expected the 9 canonical nodes");
    for (nk, nd) in nodes {
        let p = f64_of(&nd["rnr_p"], &format!("{nk}.rnr_p"));
        assert!((0.0..=1.0).contains(&p));
        assert!(nd["rnr_reason"].as_str().is_some_and(|s| !s.is_empty()), "{nk}: rnr_reason");
        f64_of(&nd["confidence_gap"], &format!("{nk}.confidence_gap"));
    }
    let (st, pool) = env.get("/v1/pool");
    assert_eq!(st, 200);
    assert!(pool["pool_priors"].is_object());
    assert_eq!(pool["recent_hands"].as_array().unwrap().len(), hands.min(25));

    // Unknown session ids are rejected (400 like api.py), never silently re-created.
    let (st, err) = env.post("/v1/table/action", json!({"session_id": "nope", "action": "fold"}));
    assert_eq!(st, 400, "{err}");
    assert!(err["error"].as_str().unwrap().starts_with("Action rejected: "));
}

// =========================================================================
// 2. Custom simulator 6-max: create -> step/action/undo -> rebuy -> next-hand (+ auto-rebuy rule)
// =========================================================================
#[test]
fn e2e_custom_simulator_6max_full_lifecycle() {
    let env = TempEnv::new("custom_6max");

    let (st, presets) = env.get("/v1/custom-table/presets");
    assert_eq!(st, 200);
    let preset_obj = presets["presets"].as_object().expect("presets object");
    for key in ["live_6max_autopilot", "hu_100bb", "sixmax_mixed", "sixmax_manual", "ninemax_fullring"] {
        assert!(preset_obj.contains_key(key), "missing preset {key}");
    }

    let seats_cfg = [("E2E_Hero6", "human", 100.0), ("Poketext_RTA", "ai_rta", 120.0), ("Bot_TAG", "bot_tag", 100.0),
        ("Bot_LAG", "bot_lag", 140.0), ("Bot_CS", "bot_calling_station", 80.0), ("Bot_Nit", "bot_nit", 90.0)];
    let (st, mut sess) = env.post("/v1/custom-table/create", json!({
        "name": "E2E 6-Max Table", "small_blind": 0.5, "big_blind": 1.0, "ante": 0.1, "straddle": true,
        "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "auto", "step_mode": true, "advisor_enabled": true,
        "button_seat": 0, "hero_seat": 0,
        "seats": seats_cfg.iter().map(|(p, c, s)| json!({"player_id": p, "controller": c, "stack_bb": s})).collect::<Vec<_>>(),
    }));
    assert_eq!(st, 200, "create 6-max failed: {sess}");
    let session_keys = ["session_id", "name", "game_type", "num_seats", "active_seats", "active_hand_seats", "hand_number", "street",
        "small_blind", "big_blind", "ante", "straddle", "straddle_active", "rake_pct", "rake_cap_bb", "deck_mode", "step_mode",
        "dynamic_ecosystem", "pending_rules", "state_version", "pending_bot_step", "hero_autopilot", "advisor_enabled", "auto_top_up",
        "button_seat", "hero_seat", "actor_seat", "actor_player_id", "actor_controller", "last_acted_seat", "board", "used_cards",
        "pot_bb", "current_bet_bb", "to_call_bb", "rake_bb", "awaiting_cards", "finished", "can_undo", "winner_summary", "side_pots",
        "seats", "legal_actions", "actions", "event_feed", "advisor"];
    let seat_keys = ["seat", "player_id", "controller", "stack_bb", "initial_stack_bb", "committed_street_bb", "committed_total_bb",
        "in_hand", "all_in", "cards", "has_known_cards", "is_actor", "is_button", "is_hero", "just_acted", "last_action_label",
        "last_stack_delta_bb", "leave_after_hand", "net_bb_last_hand", "pending_rebuy_bb", "pending_replacement", "pending_set_stack_bb",
        "position", "profile", "sitting_out", "total_net_bb", "waiting_for_next_hand", "hands_sat_out", "ai_telemetry"];
    assert_keys(&sess, &session_keys, "custom session");
    for seat in sess["seats"].as_array().unwrap() {
        assert_keys(seat, &seat_keys, "custom seat");
    }
    let sid = sess["session_id"].as_str().unwrap().to_string();
    assert_eq!(sess["num_seats"], 6);
    assert_eq!(sess["game_type"], "nlhe_6max");
    assert_eq!(sess["straddle_active"], true);
    assert_eq!(sess["hand_number"], 1);
    // Forced money: SB 0.5 + BB 1 + straddle 2 + six antes of 0.1.
    assert!((sess["pot_bb"].as_f64().unwrap() - 4.1).abs() < 1e-6, "forced bets: {}", sess["pot_bb"]);

    let initial_total: f64 = seats_cfg.iter().map(|s| s.2).sum();
    // While a hand runs: stacks + pot (+ rake once settled, when the pot is paid out).
    let total = |s: &Value| -> f64 {
        let stacks: f64 = s["seats"].as_array().unwrap().iter().map(|x| x["stack_bb"].as_f64().unwrap()).sum();
        let pot = if s["finished"] == true { 0.0 } else { s["pot_bb"].as_f64().unwrap() };
        stacks + pot + s["rake_bb"].as_f64().unwrap()
    };
    assert!((total(&sess) - initial_total).abs() < 0.1);

    let (st, list) = env.get("/v1/custom-table/sessions");
    assert_eq!(st, 200);
    let row = list["sessions"].as_array().unwrap().iter().find(|s| s["session_id"] == sid).expect("session listed");
    assert_keys(row, &["session_id", "name", "game_type", "num_seats", "active_seats", "hand_number", "street", "pot_bb", "finished",
        "step_mode", "dynamic_ecosystem", "state_version"], "sessions row");
    let (st, fetched) = env.get(&format!("/v1/custom-table/{sid}"));
    assert_eq!(st, 200);
    assert_eq!(fetched["session_id"], sid);

    let mut tested_undo = false;
    let mut last_version = sess["state_version"].as_u64().unwrap();
    let mut guard = 0;
    while sess["finished"] != true {
        guard += 1;
        assert!(guard < 120, "6-max hand did not finish");
        if sess["pending_bot_step"] == true {
            let (st, next) = env.post("/v1/custom-table/step", json!({"session_id": sid, "auto_next_hand": false}));
            assert_eq!(st, 200, "step failed: {next}");
            sess = next;
        } else {
            let legals = sess["legal_actions"].as_array().expect("legal_actions").clone();
            assert!(!legals.is_empty(), "hero to act without legal actions: {sess}");
            assert_eq!(sess["actor_seat"], 0, "only the human hero should wait for input");
            if !sess["advisor"].is_null() {
                assert_valid_advisor(&sess["advisor"], &legals, "6max advisor");
            }
            let (act, amt) = pick_passive(&legals);
            if !tested_undo {
                let before = sess.clone();
                let (st, after) = env.post("/v1/custom-table/action", json!({"session_id": sid, "action": act, "amount": amt, "advisor_enabled": true}));
                assert_eq!(st, 200, "action before undo failed: {after}");
                assert_eq!(after["can_undo"], true);
                let (st, undone) = env.post("/v1/custom-table/undo", json!({"session_id": sid}));
                assert_eq!(st, 200, "undo failed: {undone}");
                for k in ["actor_seat", "pot_bb", "street", "board", "to_call_bb", "current_bet_bb", "actions"] {
                    assert_eq!(undone[k], before[k], "undo did not restore {k}");
                }
                let stacks = |s: &Value| s["seats"].as_array().unwrap().iter().map(|x| x["stack_bb"].clone()).collect::<Vec<_>>();
                assert_eq!(stacks(&undone), stacks(&before), "undo did not restore stacks");
                tested_undo = true;
            }
            let (st, next) = env.post("/v1/custom-table/action", json!({"session_id": sid, "action": act, "amount": amt, "advisor_enabled": true}));
            assert_eq!(st, 200, "action failed: {next}");
            sess = next;
        }
        let v = sess["state_version"].as_u64().unwrap();
        assert!(v > last_version, "state_version must increase on every mutation ({last_version} -> {v})");
        last_version = v;
        assert!((total(&sess) - initial_total).abs() < 0.15, "chip conservation violated at step {guard}: {}", total(&sess));
    }
    assert!(tested_undo, "hero never acted, undo not exercised");
    let rake1 = sess["rake_bb"].as_f64().unwrap();
    assert!((0.0..=3.0 + 1e-9).contains(&rake1), "rake {rake1} above the 3bb cap");
    assert!(sess["winner_summary"].as_str().is_some_and(|s| !s.is_empty()));

    // Hand 1 persisted with all six players.
    let (_, players_body) = env.get("/v1/players");
    for (pid, _, _) in seats_cfg {
        let row = players_body["players"].as_array().unwrap().iter().find(|p| p["player_id"] == pid);
        let row = row.unwrap_or_else(|| panic!("{pid} not persisted: {players_body}"));
        assert_eq!(row["hands_played"], 1);
        assert_eq!(row["table_format"], "6max");
    }
    let (_, pool) = env.get("/v1/pool");
    assert_eq!(pool["recent_hands"].as_array().unwrap().len(), 1);

    // Immediate rebuy for the hero.
    let hero_before = sess["seats"][0]["stack_bb"].as_f64().unwrap();
    let (st, rebought) = env.post("/v1/custom-table/players/rebuy", json!({"session_id": sid, "seat": 0, "add_bb": 25.0, "apply_mode": "immediate"}));
    assert_eq!(st, 200, "rebuy failed: {rebought}");
    let hero_after = rebought["seats"][0]["stack_bb"].as_f64().unwrap();
    assert!((hero_after - hero_before - 25.0).abs() < 0.01, "rebuy: {hero_before} -> {hero_after}");

    // Next hand: custom_table.py resets stacks below 1bb, or bots below 25bb (or everyone with
    // auto_top_up), back to their initial stack and logs a "rebuy" event for each of them.
    let expected: Vec<(f64, bool)> = rebought["seats"].as_array().unwrap().iter().map(|x| {
        let (stack, init) = (x["stack_bb"].as_f64().unwrap(), x["initial_stack_bb"].as_f64().unwrap());
        let human_like = matches!(x["controller"].as_str(), Some("human" | "manual"));
        let top_up = stack < 1.0 || (!human_like && stack < 25.0);
        if top_up && stack < init - 1e-6 { (init, true) } else { (stack, false) }
    }).collect();
    let (st, hand2) = env.post("/v1/custom-table/next-hand", json!({"session_id": sid, "rotate_button": true, "advisor_enabled": true}));
    assert_eq!(st, 200, "next-hand failed: {hand2}");
    assert_eq!(hand2["hand_number"], 2);
    assert_eq!(hand2["button_seat"], 1, "button rotates one seat");
    assert_eq!(hand2["rake_bb"], 0.0);
    let expected_total: f64 = expected.iter().map(|e| e.0).sum();
    let stacks2: f64 = hand2["seats"].as_array().unwrap().iter().map(|x| x["stack_bb"].as_f64().unwrap()).sum();
    assert!((stacks2 + hand2["pot_bb"].as_f64().unwrap() - expected_total).abs() < 0.05,
        "hand 2 chips: stacks {stacks2} + pot {} != {expected_total}", hand2["pot_bb"]);
    let rebuy_events: BTreeSet<u64> = hand2["event_feed"].as_array().unwrap().iter()
        .filter(|e| e["kind"] == "rebuy" && e["hand_number"] == 2)
        .map(|e| e["seat"].as_u64().unwrap())
        .collect();
    let expected_events: BTreeSet<u64> = expected.iter().enumerate().filter(|(_, e)| e.1).map(|(i, _)| i as u64).collect();
    assert_eq!(rebuy_events, expected_events, "auto-rebuy events for hand 2");
    assert!((hand2["pot_bb"].as_f64().unwrap() - 4.1).abs() < 1e-6, "hand 2 forced bets");

    // Seat management while the hand runs: the new player waits for the next hand.
    let (st, added) = env.post("/v1/custom-table/players/add", json!({"session_id": sid, "player_id": "E2E_Late", "controller": "bot_tag", "stack_bb": 60}));
    assert_eq!(st, 200, "{added}");
    assert_eq!(added["num_seats"], 7);
    assert_eq!(added["seats"][6]["waiting_for_next_hand"], true);
    assert_eq!(added["seats"][6]["in_hand"], false);
    // custom_table.py: removing a seat during a live hand only queues the departure.
    let (st, removed) = env.post("/v1/custom-table/players/remove", json!({"session_id": sid, "seat": 6}));
    assert_eq!(st, 200, "{removed}");
    assert_eq!(removed["num_seats"], 7);
    assert_eq!(removed["seats"][6]["leave_after_hand"], true);
    assert!(removed["event_feed"].as_array().unwrap().iter().any(|e| e["kind"] == "seat_leave_queued" && e["seat"] == 6));
    assert_eq!(removed["hand_number"], 2, "the running hand is not interrupted");

    // Error mapping like api.py: unknown session -> 404, missing key -> 404 KeyError text.
    let (st, err) = env.post("/v1/custom-table/undo", json!({"session_id": "nope"}));
    assert_eq!(st, 404, "{err}");
    let (st, err) = env.post("/v1/custom-table/players/rebuy", json!({"session_id": sid}));
    assert_eq!((st, err["error"].as_str()), (404, Some("'seat'")));
}

// =========================================================================
// 3. Hand-history import (PokerStars + GGPoker) + study journal + session isolation
// =========================================================================
const PS_SHOWDOWN_FIXTURE: &str = "\
PokerStars Hand #254123456789:  Hold'em No Limit ($0.50/$1.00 USD) - 2026/12/18 21:30:00 CET [2026/12/18 15:30:00 ET]
Table 'Aldebaran III' 6-max Seat #3 is the button
Seat 1: Alice ($100 in chips)
Seat 2: Bob ($98.50 in chips)
Seat 3: Hero ($120 in chips)
Seat 4: Dave ($1,234.50 in chips)
Seat 5: Eve ($80 in chips)
Seat 6: Frank ($100 in chips)
Dave: posts small blind $0.50
Eve: posts big blind $1
*** HOLE CARDS ***
Dealt to Hero [Ah Kd]
Frank: folds
Alice: raises $2 to $3
Bob: folds
Hero: calls $3
Dave: raises $12 to $15
Eve: folds
Alice: raises $25 to $40
Hero: calls $37
Dave: folds
*** FLOP *** [Ks 7d 2c]
Alice: checks
Hero: bets $30
Alice: calls $30
*** TURN *** [Ks 7d 2c] [Jh]
Alice: checks
Hero: bets $20
Alice: calls $20
*** RIVER *** [Ks 7d 2c Jh] [3s]
Alice: checks
Hero: bets $30
Alice: calls $10 and is all-in
Uncalled bet ($20) returned to Hero
*** SHOW DOWN ***
Alice: shows [Qs Qd] (a pair of Queens)
Hero: shows [Ah Kd] (a pair of Kings)
Hero collected $212 from pot
*** SUMMARY ***
Total pot $216 | Rake $4
Board [Ks 7d 2c Jh 3s]
Seat 1: Alice showed [Qs Qd] and lost with a pair of Queens
Seat 2: Bob folded before Flop (didn't bet)
Seat 3: Hero (button) showed [Ah Kd] and won ($212) with a pair of Kings
Seat 4: Dave (small blind) folded before Flop
Seat 5: Eve (big blind) folded before Flop
Seat 6: Frank folded before Flop (didn't bet)";

const GG_ANTE_STRADDLE_FIXTURE: &str = "\
Poker Hand #RC1234567890: Hold'em No Limit ($0.01/$0.02) - 2026/12/18 21:30:00
Table 'RushAndCash12345' 6-max Seat #1 is the button
Seat 1: 1a2b3c4d ($2 in chips)
Seat 2: 5e6f7a8b ($2.50 in chips)
Seat 3: Hero ($5 in chips)
Seat 4: 9c0d1e2f ($1.80 in chips)
Seat 5: 3a4b5c6d ($2 in chips)
1a2b3c4d: posts the ante $0.01
5e6f7a8b: posts the ante $0.01
Hero: posts the ante $0.01
9c0d1e2f: posts the ante $0.01
3a4b5c6d: posts the ante $0.01
5e6f7a8b: posts small blind $0.01
Hero: posts big blind $0.02
9c0d1e2f: posts straddle $0.04
*** HOLE CARDS ***
Dealt to 1a2b3c4d 
Dealt to 5e6f7a8b 
Dealt to Hero [Ah Kd]
Dealt to 9c0d1e2f 
Dealt to 3a4b5c6d 
3a4b5c6d: folds
1a2b3c4d: calls $0.04
5e6f7a8b: folds
Hero: raises $0.08 to $0.12
9c0d1e2f: calls $0.08
1a2b3c4d: calls $0.08
*** FLOP *** [Kc 8h 3d]
Hero: bets $0.20
9c0d1e2f: folds
1a2b3c4d: folds
Uncalled bet ($0.20) returned to Hero
Hero collected $0.40 from pot
*** SUMMARY ***
Total pot $0.42 | Rake $0.02 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Kc 8h 3d]
Seat 1: 1a2b3c4d (button) folded on the Flop
Seat 2: 5e6f7a8b (small blind) folded before Flop
Seat 3: Hero (big blind) collected ($0.40)
Seat 4: 9c0d1e2f folded on the Flop
Seat 5: 3a4b5c6d folded before Flop (didn't bet)";

const GG_SHOWDOWN_FIXTURE: &str = "\
Poker Hand #RC2234567891: Hold'em No Limit ($0.05/$0.10) - 2026/12/18 22:05:10
Table 'RushAndCash777' 6-max Seat #2 is the button
Seat 1: Hero ($10 in chips)
Seat 2: a1b2c3d4 ($12.35 in chips)
Seat 3: e5f6a7b8 ($9 in chips)
e5f6a7b8: posts small blind $0.05
Hero: posts big blind $0.10
*** HOLE CARDS ***
Dealt to Hero [Qh Qc]
Dealt to a1b2c3d4 
Dealt to e5f6a7b8 
a1b2c3d4: raises $0.20 to $0.30
e5f6a7b8: folds
Hero: raises $0.90 to $1.20
a1b2c3d4: calls $0.90
*** FLOP *** [Qd 7s 2h]
Hero: bets $1.50
a1b2c3d4: raises $4 to $5.50
Hero: raises $3.30 to $8.80 and is all-in
a1b2c3d4: calls $3.30
*** TURN *** [Qd 7s 2h] [3c]
*** RIVER *** [Qd 7s 2h 3c] [9s]
*** SHOWDOWN ***
Hero: shows [Qh Qc] (three of a kind, Queens)
a1b2c3d4: shows [Kh Kd] (a pair of Kings)
Hero collected $19.10 from pot
*** SUMMARY ***
Total pot $20.05 | Rake $0.95 | Jackpot $0 | Bingo $0 | Fortune $0 | Tax $0
Board [Qd 7s 2h 3c 9s]
Seat 1: Hero (big blind) showed [Qh Qc] and won ($19.10) with three of a kind, Queens";

#[test]
fn e2e_hand_history_import_and_study_journal() {
    let env = TempEnv::new("history_study");

    // One live custom table: study replays must never show up next to it (api.py keeps a
    // private study_table_manager, seed 4242).
    let (st, live) = env.post("/v1/custom-table/create", json!({"preset": "hu_100bb"}));
    assert_eq!(st, 200);
    let live_sid = live["session_id"].as_str().unwrap().to_string();

    let combined = [PS_SHOWDOWN_FIXTURE, GG_ANTE_STRADDLE_FIXTURE, GG_SHOWDOWN_FIXTURE].join("\n\n\n");
    // Paged exactly like the UI importer: `offset` + `limit`, looping on `next_offset` until null.
    let mut offset = json!(0);
    let mut pages = 0;
    let (mut imported, mut duplicates, mut failed, mut reviews_created) = (0, 0, 0, 0);
    let mut results: Vec<Value> = Vec::new();
    let mut sites: BTreeSet<String> = BTreeSet::new();
    while !offset.is_null() {
        pages += 1;
        assert!(pages <= 3, "importer never finished paging");
        let (st, page) = env.post("/v1/history/import", json!({"text": combined, "offset": offset, "limit": 2,
            "review_hero_decisions": true, "rake_pct": 0.05, "rake_cap_bb": 3.0}));
        assert_eq!(st, 200, "history import page {pages} failed: {page}");
        assert_keys(&page, &["total_hands", "offset", "next_offset", "imported", "duplicates", "failed", "reviews_created", "results",
            "sites", "heroes", "parse_errors"], "import page");
        assert_eq!(page["total_hands"], 3);
        assert_eq!(page["offset"], offset);
        assert_eq!(page["heroes"], json!(["Hero"]));
        if offset != 0 {
            assert_eq!(page["parse_errors"], json!([]), "parse errors are only reported on the first page");
        }
        imported += page["imported"].as_i64().unwrap();
        duplicates += page["duplicates"].as_i64().unwrap();
        failed += page["failed"].as_i64().unwrap();
        reviews_created += page["reviews_created"].as_i64().unwrap();
        results.extend(page["results"].as_array().unwrap().iter().cloned());
        sites.extend(page["sites"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()));
        offset = page["next_offset"].clone();
    }
    assert_eq!(pages, 2, "3 hands with limit 2 = 2 pages");
    assert_eq!((imported, duplicates, failed), (3, 0, 0), "results: {results:?}");
    assert_eq!(results.len(), 3);
    assert!(sites.iter().any(|s| s.contains("pokerstars")) && sites.iter().any(|s| s.contains("gg")), "sites: {sites:?}");
    for r in &results {
        assert_keys(r, &["hand_id", "status", "reviews", "hero_net_bb", "warnings"], "import result");
        assert_eq!(r["status"], "imported", "{r}");
    }
    let per_hand: i64 = results.iter().map(|r| r["reviews"].as_i64().unwrap()).sum();
    assert_eq!(per_hand, reviews_created);
    assert!(reviews_created >= 8, "expected >= 8 hero decisions reviewed, got {reviews_created}");

    // Re-import is deduplicated by hand id and creates nothing.
    let (st, dup) = env.post("/v1/history/import", json!({"text": combined, "review_hero_decisions": true}));
    assert_eq!(st, 200);
    assert_eq!((dup["imported"].as_i64(), dup["duplicates"].as_i64(), dup["reviews_created"].as_i64()), (Some(0), Some(3), Some(0)));

    let (st, journal) = env.get_q("/v1/study/reviews", "limit=100&source=hand_history");
    assert_eq!(st, 200, "{journal}");
    let reviews = journal["reviews"].as_array().expect("reviews array");
    assert_eq!(reviews.len() as i64, reviews_created);
    assert_eq!(journal["summary"]["total"], reviews_created);
    assert_keys(&journal["summary"], &["total", "by_verdict", "by_street", "by_action"], "summary");
    let by_verdict_total: i64 = journal["summary"]["by_verdict"].as_object().unwrap().values().map(|v| v.as_i64().unwrap()).sum();
    assert_eq!(by_verdict_total, reviews_created);
    let valid_verdicts = ["principal", "mixta", "poco_frecuente", "desvio"];
    for r in reviews {
        assert_keys(r, &["id", "created_at", "source", "source_ref", "street", "position", "hero_cards", "board", "pot_bb", "to_call_bb",
            "effective_stack_bb", "players_in_hand", "hero_action", "hero_amount_bb", "hero_key", "hero_freq", "best_key", "best_freq",
            "ev_loss_bb", "verdict", "strategy", "advisor", "spot", "notes"], "review row");
        assert_eq!(r["source"], "hand_history");
        let verdict = r["verdict"].as_str().expect("verdict");
        assert!(valid_verdicts.contains(&verdict), "unexpected verdict '{verdict}'");
        let hf = f64_of(&r["hero_freq"], "hero_freq");
        let bf = f64_of(&r["best_freq"], "best_freq");
        assert!((0.0..=1.0).contains(&hf) && (0.0..=1.0).contains(&bf) && hf <= bf + 1e-9, "freqs {hf} / {bf}");
        if !r["ev_loss_bb"].is_null() {
            assert!(f64_of(&r["ev_loss_bb"], "ev_loss_bb") >= -1e-6);
        }
        assert_finite_strategy(&r["strategy"], "imported review");
        assert_tier_labeled(&r["advisor"]["engine_tier"], "imported review advisor");
        assert_ne!(r["advisor"]["metadata"]["rnr_active"], true, "study advice must be pure GTO");
    }

    // parse_qs drops a blank `source=`: all reviews come back.
    let (st, all_src) = env.get_q("/v1/study/reviews", "limit=200&source=");
    assert_eq!(st, 200);
    assert_eq!(all_src["reviews"].as_array().unwrap().len() as i64, reviews_created);
    let (st, bad) = env.get_q("/v1/study/reviews", "limit=abc");
    assert_eq!(st, 400, "{bad}");

    // Direct review of a hand-entered flop spot.
    let (st, direct) = env.post("/v1/study/review", json!({
        "draft": {"name": "E2E Flop Spot", "small_blind": 0.5, "big_blind": 1.0, "ante": 0.0, "straddle": false, "rake_pct": 0.05,
            "rake_cap_bb": 3.0, "button_seat": 0, "hero_seat": 0, "street": "flop", "initial_board": "Ks7d2c", "initial_pot_bb": 6.5,
            "seats": [
                {"player_id": "StudyHero", "stack_bb": 97.0, "hole_cards": "AhKd", "status": "active", "street_bet_bb": 0.0},
                {"player_id": "StudyVillain", "stack_bb": 97.0, "hole_cards": "", "status": "active", "street_bet_bb": 2.0}]},
        "hero_action": {"action": "call", "amount_bb": 2.0},
        "source": "manual", "source_ref": "e2e-flop-1", "notes": "Top pair top kicker facing cbet"
    }));
    assert_eq!(st, 200, "POST /v1/study/review failed: {direct}");
    assert_keys(&direct, &["id", "spot", "hero_action", "advisor", "comparison", "replayed_actions", "warnings"], "study review");
    let direct_id = direct["id"].as_i64().expect("review id");
    assert!(valid_verdicts.contains(&direct["comparison"]["verdict"].as_str().unwrap()));
    assert_finite_strategy(&direct["advisor"]["strategy"], "direct review");
    let (st, missing) = env.post("/v1/study/review", json!({"draft": {}}));
    assert_eq!(st, 400, "{missing}");

    // Isolation: only the live table is listed.
    let (st, sessions) = env.get("/v1/custom-table/sessions");
    assert_eq!(st, 200);
    let ids: Vec<&Value> = sessions["sessions"].as_array().unwrap().iter().map(|s| &s["session_id"]).collect();
    assert_eq!(ids, vec![&json!(live_sid)], "study replays leaked into live sessions: {sessions}");

    // Delete, then delete again (idempotent `deleted: false`).
    let (st, del) = env.post("/v1/study/reviews/delete", json!({"id": direct_id}));
    assert_eq!((st, del["deleted"].as_bool()), (200, Some(true)));
    let (st, del2) = env.post("/v1/study/reviews/delete", json!({"id": direct_id}));
    assert_eq!((st, del2["deleted"].as_bool()), (200, Some(false)));
    let (st, after) = env.get_q("/v1/study/reviews", "limit=200");
    assert_eq!(st, 200);
    let after = after["reviews"].as_array().unwrap();
    assert_eq!(after.len() as i64, reviews_created);
    assert!(!after.iter().any(|r| r["id"] == direct_id));
}

// =========================================================================
// 4. Solver Lab /v1/solve/spot: river, turn, flop with rake + GTO-vs-RNR comparison
// =========================================================================
#[test]
fn e2e_solver_lab_flop_turn_river_rake_and_rnr() {
    let env = TempEnv::new("solver_lab");
    let cases = [
        ("river", json!({"board": "AsKd7c2s9h", "oop_range": "AA,KK,99,77,76s,65s", "ip_range": "QQ,JJ,TT,AQs,KQs", "pot": 20.0,
            "effective_stack": 40.0, "acting_player": 0, "bet_sizes": [0.5, 1.0], "rake_pct": 0.05, "rake_cap": 3.0, "rnr_p": 0.55,
            "villain_bias": {"fold": 0.80, "call": 0.15, "raise": 0.05}, "compare_gto_vs_rnr": true, "iterations": 120})),
        // `villain_action_bias` is accepted as an alias of `villain_bias`.
        ("turn", json!({"board": "KsQh7d3c", "oop_range": "KK,QQ,77,KQs,JTs,T9s", "ip_range": "AA,JJ,TT,AQo,KJs", "pot": 18.0,
            "effective_stack": 54.0, "acting_player": 1, "bet_sizes": [0.5, 1.0], "rake_pct": 0.05, "rake_cap": 3.0, "rnr_p": 0.45,
            "villain_action_bias": {"fold": 0.15, "call": 0.80, "raise": 0.05}, "compare_gto_vs_rnr": true, "iterations": 80})),
        ("flop", json!({"board": "AsKd7c", "oop_range": "AA,KK,77,AKs,AQs,JTs", "ip_range": "QQ,JJ,TT,AQo,KJs", "pot": 12.0,
            "effective_stack": 60.0, "acting_player": 0, "bet_sizes": [0.33, 0.75], "rake_pct": 0.05, "rake_cap": 3.0, "rnr_p": 0.40,
            "villain_bias": {"fold": 0.75, "call": 0.20, "raise": 0.05}, "compare_gto_vs_rnr": true, "iterations": 50})),
    ];
    for (street, payload) in cases {
        let (st, res) = env.post("/v1/solve/spot", payload.clone());
        assert_eq!(st, 200, "solve {street} failed: {res}");
        assert_keys(&res, &["street", "board", "isomorphic_flop", "cache_hit", "pot", "effective_stack", "acting_player", "oop_combos",
            "ip_combos", "oop_ev", "ip_ev", "exploitability_pct_pot", "gto_safety_exploitability_pct", "rnr_p", "rake_pct",
            "iterations_run", "latency_ms", "root_actions", "aggregate_strategy", "grid_13x13", "gto_comparison"], street);
        assert_eq!(res["street"], street);
        assert_eq!(res["acting_player"], payload["acting_player"]);
        assert_eq!(res["isomorphic_flop"].is_string(), street == "flop", "isomorphic_flop only on flops");
        for k in ["oop_ev", "ip_ev", "exploitability_pct_pot", "gto_safety_exploitability_pct", "rnr_p", "latency_ms"] {
            f64_of(&res[k], &format!("{street}.{k}"));
        }
        assert!(res["exploitability_pct_pot"].as_f64().unwrap() >= 0.0);
        assert!(res["oop_combos"].as_u64().unwrap() > 0 && res["ip_combos"].as_u64().unwrap() > 0);
        assert_finite_strategy(&res["aggregate_strategy"], street);
        let roots: BTreeSet<String> = res["root_actions"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
        let agg: BTreeSet<String> = res["aggregate_strategy"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(roots, agg, "{street}: aggregate strategy over the root actions");

        let grid = res["grid_13x13"].as_array().expect("grid");
        assert_eq!(grid.len(), 13);
        let mut in_range = 0usize;
        let mut combos = 0u64;
        for row in grid {
            assert_eq!(row.as_array().unwrap().len(), 13);
            for cell in row.as_array().unwrap() {
                assert_keys(cell, &["hand", "in_range", "combos", "ev", "best_action", "strategy"], "grid cell");
                if cell["in_range"] == true {
                    in_range += 1;
                    combos += cell["combos"].as_u64().unwrap();
                    f64_of(&cell["ev"], "cell ev");
                    assert!(roots.contains(cell["best_action"].as_str().unwrap()), "best_action not a root action");
                    assert_finite_strategy(&cell["strategy"], "grid cell");
                }
            }
        }
        assert!(in_range > 0, "{street}: empty grid");
        let acting_combos = if payload["acting_player"] == 0 { &res["oop_combos"] } else { &res["ip_combos"] };
        assert_eq!(combos, acting_combos.as_u64().unwrap(), "{street}: grid covers the acting range");

        let cmp = res["gto_comparison"].as_object().unwrap_or_else(|| panic!("{street}: missing gto_comparison"));
        for k in ["gto_oop_ev", "gto_ip_ev", "gto_exploitability_pct_pot", "rnr_ev_delta_chips", "rnr_ev_delta_pct_pot"] {
            f64_of(&cmp[k], &format!("{street}.gto_comparison.{k}"));
        }
        assert_finite_strategy(&cmp["gto_aggregate_strategy"], "gto aggregate");
        // Delta is hero (acting player) EV under RNR minus under GTO, in % of pot.
        let hero_ev = if payload["acting_player"] == 0 { res["oop_ev"].as_f64().unwrap() } else { res["ip_ev"].as_f64().unwrap() };
        let hero_gto = if payload["acting_player"] == 0 { cmp["gto_oop_ev"].as_f64().unwrap() } else { cmp["gto_ip_ev"].as_f64().unwrap() };
        assert!((cmp["rnr_ev_delta_chips"].as_f64().unwrap() - (hero_ev - hero_gto)).abs() < 2e-3);
    }

    // No comparison unless RNR is on AND a bias is given (api.py).
    let (st, plain) = env.post("/v1/solve/spot", json!({"board": "AsKd7c2s9h", "oop_range": "AA,KK", "ip_range": "QQ,JJ", "iterations": 40, "compare_gto_vs_rnr": true}));
    assert_eq!(st, 200);
    assert!(plain.get("gto_comparison").is_none());
    assert_eq!(plain["rnr_p"], 0.0);

    for bad in [
        json!({"board": "AsAs7c", "oop_range": "AA", "ip_range": "KK"}),
        json!({"board": "AsKd", "oop_range": "AA", "ip_range": "KK"}),
        json!({"board": "AsKd7c", "oop_range": "AA", "ip_range": "KK", "acting_player": 2}),
        json!({"board": "AsKd7c", "oop_range": "AA", "ip_range": "KK", "pot": -5}),
        json!({"board": "AsKd7c", "oop_range": "AA", "ip_range": "KK", "rnr_p": 1.5}),
        json!({"board": "AsKd7c", "oop_range": "AA", "ip_range": "KK", "iterations": "2.5"}),
        json!({"oop_range": "AA", "ip_range": "KK"}),
    ] {
        let (st, err) = env.post("/v1/solve/spot", bad.clone());
        assert_eq!(st, 400, "{bad} -> {err}");
        assert!(err["error"].as_str().unwrap().starts_with("Solve failed: "), "{err}");
    }
}

// =========================================================================
// 5. /v1/decide on every street + /v1/decide/acpc + live RNR against a modeled opponent
// =========================================================================
#[test]
fn e2e_decide_all_streets_acpc_and_rnr_metadata() {
    let env = TempEnv::new("decide_acpc");

    // 80 hands of an extreme calling station so the certified RNR gate opens.
    let db = env.services.db.as_ref().expect("db");
    db.upsert_table(&TableRecord {
        table_id: "rnr_seed_tbl".into(), game_type: "nlhe_hu".into(), small_blind: 0.5, big_blind: 1.0, ante: 0.0,
        rake_pct: 0.05, rake_cap_bb: 3.0, no_flop_no_drop: true,
    }).unwrap();
    for i in 0..80 {
        db.record_hand(&HandRecord {
            hand_id: format!("seed_cs_{i}"), table_id: "rnr_seed_tbl".into(), deal_id: i,
            board: ["As", "Kd", "7c", "2s", "9h"].iter().map(|c| c.to_string()).collect(),
            pot_bb: 20.0, rake_bb: 1.0, final_street: "river".into(), went_to_showdown: true,
            hero_id: "Poketext_RTA".into(), villain_id: "CallingStation_E2E".into(),
            hero_net_bb: 5.0, all_in_ev_bb: 5.0, aivat_net_bb: 5.0,
            actions: vec![
                json!({"street": "preflop", "seat": 1, "player_id": "CallingStation_E2E", "action": "call", "amount": 1.0, "node_key": "preflop_rfi", "bet_frac_pot": 0.0, "decision_ms": 200.0}),
                json!({"street": "flop", "seat": 1, "player_id": "CallingStation_E2E", "action": "call", "amount": 4.0, "node_key": "flop_vs_cbet", "bet_frac_pot": 0.5, "decision_ms": 200.0}),
                json!({"street": "turn", "seat": 1, "player_id": "CallingStation_E2E", "action": "call", "amount": 6.0, "node_key": "turn_vs_bet", "bet_frac_pot": 0.6, "decision_ms": 200.0}),
                json!({"street": "river", "seat": 1, "player_id": "CallingStation_E2E", "action": "call", "amount": 8.0, "node_key": "river_vs_bet", "bet_frac_pot": 0.75, "decision_ms": 200.0}),
            ],
            showdowns: Some(vec![]),
            saw_flop_players: Some(vec!["Poketext_RTA".into(), "CallingStation_E2E".into()]),
            won_showdown_players: Some(vec!["Poketext_RTA".into()]),
        }).unwrap();
    }
    let (st, cs) = env.get("/v1/players/CallingStation_E2E");
    assert_eq!(st, 200);
    assert_eq!(cs["hands_played"], 80);
    assert!(cs["node_posteriors"]["river_vs_bet"]["rnr_p"].as_f64().unwrap() > 0.0, "{}", cs["node_posteriors"]["river_vs_bet"]);

    let decision_keys = ["hand_id", "recommended_action", "amount", "strategy", "action_evs", "engine_tier", "exploitability_pct_pot",
        "iterations", "latency_ms", "metadata"];
    let (st, pf) = env.post("/v1/decide", json!({
        "hand_id": "dec_pf", "game_type": "nlhe_hu", "street": "preflop", "hero_seat": 1, "button_seat": 1,
        "hole_cards": ["As", "Kd"], "board": [], "small_blind": 0.5, "big_blind": 1.0,
        "seats": [
            {"seat": 0, "player_id": "CallingStation_E2E", "stack": 99.0, "committed_street": 1.0, "committed_total": 1.0, "in_hand": true, "all_in": false},
            {"seat": 1, "player_id": "Poketext_RTA", "stack": 99.5, "committed_street": 0.5, "committed_total": 0.5, "in_hand": true, "all_in": false}],
        "actions": [],
        "legal_actions": [{"action": "fold", "min_amount": 0.0, "max_amount": 0.0}, {"action": "call", "min_amount": 1.0, "max_amount": 1.0},
            {"action": "raise", "min_amount": 2.0, "max_amount": 100.0}],
        "time_budget_ms": 2000
    }));
    assert_eq!(st, 200, "preflop decide failed: {pf}");
    assert_keys(&pf, &decision_keys, "decide preflop");
    assert_eq!(pf["hand_id"], "dec_pf");
    assert_eq!(pf["engine_tier"], "preflop_lookup");
    assert!(matches!(pf["recommended_action"].as_str(), Some("fold" | "call" | "raise")));
    assert_finite_strategy(&pf["strategy"], "decide preflop");

    // Python names these tiers flop_depth_limited_dcfr / turn_depth_limited_dcfr; the Rust
    // engine currently reports dcfr_flop_solver / dcfr_turn_solver (engine-owned, see
    // reports/track_f_app_e2e.md). Either way the UI must be able to label them.
    for (street, board, tiers) in [
        ("flop", vec!["Ac", "Kd", "7c"], ["flop_depth_limited_dcfr", "dcfr_flop_solver"]),
        ("turn", vec!["Ac", "Kd", "7c", "2s"], ["turn_depth_limited_dcfr", "dcfr_turn_solver"]),
        ("river", vec!["Ac", "Kd", "7c", "2s", "9h"], ["dcfr_river_solver", "dcfr_river_solver"]),
    ] {
        let (st, dec) = env.post("/v1/decide", json!({
            "hand_id": format!("dec_{street}"), "game_type": "nlhe_hu", "street": street, "hero_seat": 0, "button_seat": 1,
            "hole_cards": ["As", "Ah"], "board": board, "small_blind": 0.5, "big_blind": 1.0,
            "seats": [
                {"seat": 0, "player_id": "Poketext_RTA", "stack": 80.0, "committed_street": 0.0, "committed_total": 20.0, "in_hand": true, "all_in": false},
                {"seat": 1, "player_id": "CallingStation_E2E", "stack": 80.0, "committed_street": 0.0, "committed_total": 20.0, "in_hand": true, "all_in": false}],
            "actions": [{"street": "preflop", "seat": 1, "action": "raise", "amount": 2.5}, {"street": "preflop", "seat": 0, "action": "call", "amount": 2.5}],
            "legal_actions": [{"action": "check", "min_amount": 0.0, "max_amount": 0.0}, {"action": "bet", "min_amount": 1.0, "max_amount": 80.0}],
            "time_budget_ms": 3000
        }));
        assert_eq!(st, 200, "{street} decide failed: {dec}");
        assert_keys(&dec, &decision_keys, street);
        assert!(tiers.contains(&dec["engine_tier"].as_str().unwrap()), "{street}: tier {}", dec["engine_tier"]);
        assert_tier_labeled(&dec["engine_tier"], street);
        let action = dec["recommended_action"].as_str().unwrap();
        assert!(matches!(action, "check" | "bet"), "{street}: illegal action {action}");
        let amt = f64_of(&dec["amount"], street);
        assert!(if action == "check" { amt == 0.0 } else { (1.0..=80.0).contains(&amt) }, "{street}: amount {amt}");
        assert_finite_strategy(&dec["strategy"], street);
        assert!(f64_of(&dec["exploitability_pct_pot"], street) >= 0.0);
        let meta = &dec["metadata"];
        assert_eq!(meta["rnr_active"], true, "{street}: RNR should be active vs the seeded calling station: {meta}");
        assert!(f64_of(&meta["rnr_p"], street) > 0.0);
        assert_eq!(meta["villain_id"], "CallingStation_E2E");
        assert!(meta["rnr_reason"].as_str().is_some_and(|s| !s.is_empty()));
    }

    let (st, metrics) = env.get("/v1/metrics");
    assert_eq!(st, 200);
    assert_eq!(metrics["total_requests"], 4);
    assert_eq!(metrics["rnr_activations"], 3);
    for k in ["avg_river_exploitability_pct_pot", "avg_turn_exploitability_pct_pot", "avg_flop_exploitability_pct_pot", "avg_postflop_exploitability_pct_pot"] {
        f64_of(&metrics[k], k);
    }

    // ACPC: JSON body, plain-text body (trailing newline), numeric strings like Python float().
    let (st, a) = env.post("/v1/decide/acpc", json!({"matchstate": "MATCHSTATE:1:42::|AsAh"}));
    assert_eq!(st, 200, "{a}");
    assert_eq!(a["engine_tier"], "preflop_lookup");
    assert!(a["acpc_response"].as_str().unwrap().starts_with("MATCHSTATE:1:42::|AsAh:"));
    let (st, r) = env.post("/v1/decide/acpc", json!({"matchstate": "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h"}));
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["engine_tier"], "dcfr_river_solver");
    let line = r["acpc_response"].as_str().unwrap();
    let suffix = line.strip_prefix("MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h:").expect("echoes the matchstate");
    assert!(suffix == "c" || suffix == "f" || (suffix.starts_with('r') && suffix[1..].parse::<u32>().is_ok()), "acpc action '{suffix}'");
    let (st, raw) = env.post_raw("/v1/decide/acpc", "MATCHSTATE:1:7::|AsKd\n");
    assert_eq!(st, 200, "{raw}");
    assert!(raw["acpc_response"].as_str().unwrap().starts_with("MATCHSTATE:1:7::|AsKd:"));
    let (st, s) = env.post("/v1/decide/acpc", json!({"matchstate": "MATCHSTATE:1:8::|AsKd", "small_blind": "25", "big_blind": "50", "starting_stack": "10000"}));
    assert_eq!(st, 200, "{s}");

    for (path, body, prefix) in [
        ("/v1/decide", json!({"street": "river"}), "Invalid GameState: "),
        ("/v1/decide/acpc", json!({"matchstate": "GARBAGE"}), "Invalid ACPC input: "),
        ("/v1/decide/acpc", json!({}), "Invalid ACPC input: 'matchstate'"),
        ("/v1/decide/acpc", json!({"matchstate": "MATCHSTATE:1:9::|AsKd", "small_blind": "abc"}), "Invalid ACPC input: could not convert"),
    ] {
        let (st, err) = env.post(path, body);
        assert_eq!(st, 400, "{path}: {err}");
        assert!(err["error"].as_str().unwrap().starts_with(prefix), "{path}: {err}");
    }
}

// =========================================================================
// 6. Arena benchmark: both arms run, persist and are listed
// =========================================================================
#[test]
fn e2e_arena_benchmark_ab_and_persistence() {
    let env = TempEnv::new("arena_bench");
    let (st, bench) = env.post("/v1/benchmarks/run", json!({"opponent": "calling_station", "deals": 10, "rake_pct": 0.05, "rake_cap_bb": 3.0, "seed": 2026, "ab_compare_rnr": true}));
    assert_eq!(st, 200, "benchmark run failed: {bench}");
    let arm_keys = ["hero_name", "villain_name", "hands", "duplicate_pairs", "raw", "all_in_ev", "duplicate_paired", "aivat",
        "aivat_duplicate_paired", "variance_reduction_aivat_vs_raw", "variance_reduction_dup_vs_raw", "ev_by_final_street",
        "tier_usage", "latency_p50_ms", "latency_p95_ms"];
    let (a, b) = (&bench["arm_a_gto"], &bench["arm_b_rnr"]);
    assert_keys(a, &arm_keys, "arm_a_gto");
    assert_keys(b, &arm_keys, "arm_b_rnr");
    assert_eq!(a["hero_name"], "Poketext_GTO_Pure");
    assert_eq!(b["hero_name"], "Poketext_Adaptive_RNR");
    for arm in [a, b] {
        assert_eq!(arm["hands"], 20);
        assert_eq!(arm["duplicate_pairs"], 10);
        for k in ["raw", "all_in_ev", "duplicate_paired", "aivat", "aivat_duplicate_paired"] {
            let (lo, mid, hi) = (f64_of(&arm[k]["ci95_low"], k), f64_of(&arm[k]["bb_per_100"], k), f64_of(&arm[k]["ci95_high"], k));
            assert!(lo <= mid + 1e-9 && mid <= hi + 1e-9, "{k}: CI [{lo}, {hi}] does not contain {mid}");
        }
        f64_of(&arm["variance_reduction_aivat_vs_raw"], "vr");
        for t in arm["tier_usage"].as_object().unwrap().keys() {
            assert_tier_labeled(&json!(t), "benchmark tier_usage");
        }
    }
    assert!(b["rnr_activations"].as_u64().is_some());
    let vp = &bench["villain_profile_after_match"];
    assert_eq!(vp["hands_played"], 20, "only arm B persists its hands");
    assert_eq!(vp["table_format"], "heads_up");

    let (st, saved) = env.get("/v1/benchmarks");
    assert_eq!(st, 200);
    let runs = saved["benchmarks"].as_array().expect("benchmarks");
    let names: BTreeSet<&str> = runs.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, BTreeSet::from(["GTO vs calling_station (20h)", "Adaptive RNR vs calling_station (20h)"]));
    for r in runs {
        assert!(r["summary"]["raw"]["bb_per_100"].as_f64().is_some(), "stored summary: {r}");
    }

    for bad in [json!({"opponent": "nobody", "deals": 10}), json!({"deals": "abc"})] {
        let (st, err) = env.post("/v1/benchmarks/run", bad);
        assert_eq!(st, 400, "{err}");
        assert!(err["error"].as_str().unwrap().starts_with("Benchmark failed: "));
    }
    let (_, saved) = env.get("/v1/benchmarks");
    assert_eq!(saved["benchmarks"].as_array().unwrap().len(), 2, "failed runs must not persist");
}

// =========================================================================
// 7. Health, vision status, folder listing (no watcher) and database switch
// =========================================================================
#[test]
fn e2e_health_settings_db_switch_and_folder_listing_no_watch() {
    let env = TempEnv::new("health_folder");
    assert_eq!(route(&env.state, "OPTIONS", "/v1/health", "", Value::Null).status, 204);

    let (st, health) = env.get("/v1/health");
    assert_eq!(st, 200);
    assert_eq!((health["status"].as_str(), health["rnr_enabled"].as_bool(), health["db_connected"].as_bool()), (Some("ok"), Some(true), Some(true)));
    assert!(health["vision"]["backend"].is_string() && health["vision"]["available"].is_boolean());
    let (st, vstatus) = env.get("/v1/vision/status");
    assert_eq!(st, 200);
    assert_eq!(vstatus["backend"], health["vision"]["backend"]);
    assert_eq!(vstatus["vision_sdk_available"], health["vision_sdk_available"]);

    let (st, empty) = env.get("/v1/vision/folder/list");
    assert_eq!((st, &empty["folder"], &empty["images"]), (200, &Value::Null, &json!([])));
    assert_eq!(env.post("/v1/vision/folder/select", json!({"folder": env.dir.join("missing").to_string_lossy()})).0, 400);
    assert_eq!(env.post("/v1/vision/folder/select", json!({})).0, 400);

    let shots = env.dir.join("screenshots");
    std::fs::create_dir_all(shots.join("nested")).unwrap();
    let png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
    std::fs::write(shots.join("older.png"), png).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(shots.join("middle.jpg"), b"\xFF\xD8\xFF\xE0jpg").unwrap();
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(shots.join("newest.webp"), b"RIFF\x00\x00\x00\x00WEBP").unwrap();
    std::fs::write(shots.join("ignore.txt"), b"not an image").unwrap();
    std::fs::write(shots.join("nested").join("sub.png"), png).unwrap();

    let (st, sel) = env.post("/v1/vision/folder/select", json!({"folder": shots.to_string_lossy()}));
    assert_eq!(st, 200, "{sel}");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&env.settings_path).unwrap()).unwrap();
    assert_eq!(Path::new(saved["screenshot_folder"].as_str().unwrap()), shots);
    assert_eq!(Path::new(saved["database_path"].as_str().unwrap()), env.db_path, "selecting a folder keeps the DB setting");

    let names = |v: &Value| v["images"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (st, listed) = env.get("/v1/vision/folder/list");
    assert_eq!(st, 200, "{listed}");
    assert_eq!(names(&listed), vec!["newest.webp", "middle.jpg", "older.png"], "newest first, images only, not recursive");
    let mtimes: Vec<i64> = listed["images"].as_array().unwrap().iter().map(|x| x["modified"].as_i64().unwrap()).collect();
    assert!(mtimes.windows(2).all(|w| w[0] >= w[1]));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    assert!((now - mtimes[0]).abs() < 120, "`modified` is epoch seconds (the UI multiplies by 1000)");

    let (st, read_ok) = env.post("/v1/vision/folder/read", json!({"name": "older.png"}));
    assert_eq!(st, 200, "{read_ok}");
    assert_eq!((read_ok["name"].as_str(), read_ok["media_type"].as_str()), (Some("older.png"), Some("image/png")));
    use base64::Engine;
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(read_ok["image_base64"].as_str().unwrap()).unwrap(), png);
    for (name, status) in [("../settings.json", 400), ("nested/sub.png", 400), ("nested\\sub.png", 400), ("", 400), ("missing.png", 404), ("ignore.txt", 404)] {
        assert_eq!(env.post("/v1/vision/folder/read", json!({"name": name})).0, status, "read {name:?}");
    }

    // A file added later is NOT picked up by anything in the background: nothing is analyzed;
    // it only appears in the next explicit listing.
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(shots.join("added_later.png"), png).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let (_, m) = env.get("/v1/metrics");
    assert_eq!(m["total_requests"], 0, "no decision/analysis ran on its own");
    let (_, listed2) = env.get("/v1/vision/folder/list");
    assert_eq!(names(&listed2), vec!["added_later.png", "newest.webp", "middle.jpg", "older.png"]);

    // Database switch: validation, persistence, and a fresh service set on the new file.
    let (st, live) = env.post("/v1/custom-table/create", json!({"preset": "hu_100bb"}));
    assert_eq!(st, 200);
    let old_sid = live["session_id"].as_str().unwrap().to_string();
    let (st, db_get) = env.get("/v1/settings/database");
    assert_eq!(st, 200);
    assert_eq!(Path::new(db_get["database_path"].as_str().unwrap()), env.db_path);
    assert_eq!(env.post("/v1/settings/database", json!({"path": env.dir.join("nope.db").to_string_lossy()})).0, 400);
    assert_eq!(env.post("/v1/settings/database", json!({})).0, 400);
    let corrupt = env.dir.join("corrupt.db");
    std::fs::write(&corrupt, b"this is definitely not a sqlite database").unwrap();
    let (st, err) = env.post("/v1/settings/database", json!({"path": corrupt.to_string_lossy()}));
    assert_eq!(st, 400, "{err}");
    assert_eq!(env.get(&format!("/v1/custom-table/{old_sid}")).0, 200, "a rejected switch keeps the running services");

    let db2 = env.dir.join("second.db");
    poketext_storage::PoketextDb::open(&db2).expect("create second db");
    let (st, sw) = env.post("/v1/settings/database", json!({"path": db2.to_string_lossy()}));
    assert_eq!(st, 200, "{sw}");
    assert_eq!(Path::new(sw["database_path"].as_str().unwrap()), db2);
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&env.settings_path).unwrap()).unwrap();
    assert_eq!(Path::new(saved["database_path"].as_str().unwrap()), db2);
    assert_eq!(Path::new(saved["screenshot_folder"].as_str().unwrap()), shots, "switching DB keeps the folder setting");
    let (_, health2) = env.get("/v1/health");
    assert_eq!((health2["db_connected"].as_bool(), health2["rnr_enabled"].as_bool()), (Some(true), Some(true)));
    // The new services start empty: tables of the old database are gone (the UI drops them).
    assert_eq!(env.get(&format!("/v1/custom-table/{old_sid}")).0, 404);
    assert_eq!(env.get("/v1/custom-table/sessions").1["sessions"], json!([]));
    let (_, players) = env.get("/v1/players");
    assert_eq!(players["players"], json!([]));
}

/// Services whose one route blocks until the test lets it finish.
struct SlowServices {
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}
impl crate::api::Services for SlowServices {
    fn dispatch(&self, _: &str, _: &str, _: &str, _: Value) -> Option<(u16, Value)> {
        self.entered.lock().unwrap().send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
        Some((200, json!({"from": "old services"})))
    }
    fn health(&self) -> Value {
        json!({"status": "old"})
    }
}

#[test]
fn e2e_long_request_does_not_block_database_switch_or_other_requests() {
    let env = TempEnv::new("slow_request");
    let other_db = env.dir.join("other.db");
    poketext_storage::PoketextDb::open(&other_db).unwrap();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    *env.state.services.write().unwrap() = Arc::new(SlowServices { entered: Mutex::new(entered_tx), release: Mutex::new(release_rx) });

    let state = env.state.clone();
    let slow = std::thread::spawn(move || route_raw(&state, "POST", "/v1/solve/spot", "", b"{}"));
    entered.recv().unwrap();
    // Off this thread, so that a regression fails the test instead of hanging it.
    let (done_tx, done) = std::sync::mpsc::channel();
    let state = env.state.clone();
    std::thread::spawn(move || {
        let body = json!({"path": other_db.to_string_lossy()}).to_string();
        let switched = route_raw(&state, "POST", "/v1/settings/database", "", body.as_bytes());
        done_tx.send((switched.status, route(&state, "GET", "/v1/health", "", Value::Null).body)).unwrap();
    });
    let outcome = done.recv_timeout(Duration::from_secs(20));
    release.send(()).unwrap();
    let (status, health) = outcome.expect("the switch waited for the running request");
    assert_eq!((status, &health["status"]), (200, &json!("ok")));
    assert_eq!(slow.join().unwrap().body, json!({"from": "old services"}), "the running request keeps its services");
}

#[test]
fn e2e_player_roster_rows_match_the_full_profiles() {
    let env = TempEnv::new("roster_rows");
    for opponent in ["calling_station", "lag", "tilt_drift"] {
        assert_eq!(env.post("/v1/benchmarks/run", json!({"opponent": opponent, "deals": 25, "seed": 5})).0, 200);
    }
    let (_, body) = env.get("/v1/players");
    let players = body["players"].as_array().unwrap();
    assert_eq!(players.len(), 4, "the hero and three opponents");
    for row in players {
        let (_, profile) = env.get(&format!("/v1/players/{}", row["player_id"].as_str().unwrap()));
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["player_id", "hands_played", "dominant_archetype", "archetype_probs", "hud_stats", "drift_alert", "session_net_bb", "table_format"]);
        for key in keys {
            assert_eq!(row[key], profile[key], "{key}");
        }
    }
}

// =========================================================================
// 8. Transport: raw request bodies are decoded like server/api.py
// =========================================================================
#[test]
fn e2e_raw_body_transport_matches_python_semantics() {
    let env = TempEnv::new("transport");
    let cases: &[(&str, &str, u16, &str)] = &[
        // Invalid JSON never runs a handler with defaults.
        ("/v1/table/new", "{bad", 400, "Failed to start hand: "),
        ("/v1/table/action", "{bad", 400, "Action rejected: "),
        ("/v1/decide", "{bad", 400, "Invalid GameState: "),
        ("/v1/decide/acpc", "{bad", 400, "Invalid ACPC input: "),
        ("/v1/solve/spot", "[1,2]", 400, "Solve failed: JSON object expected"),
        ("/v1/benchmarks/run", "\"x\"", 400, "Benchmark failed: JSON object expected"),
        ("/v1/custom-table/undo", "{bad", 400, ""),
        ("/v1/custom-table/undo", "\"str\"", 400, "JSON object expected"),
        ("/v1/study/review", "[1]", 400, "JSON inválido: JSON object expected"),
        ("/v1/history/import", "nope", 400, "JSON inválido: "),
        ("/v1/vision/screenshot", "{bad", 400, "JSON inválido: "),
        ("/v1/settings/database", "{bad", 400, "JSON inválido: "),
        // An empty body is `{}`.
        ("/v1/custom-table/undo", "", 404, "'session_id'"),
        ("/v1/history/import", "", 400, ""),
        // Unknown routes stay 404 whatever the body.
        ("/v1/nope", "{bad", 404, "Unknown route: /v1/nope"),
        ("/v1/custom-table/frobnicate", "{}", 404, "Unknown route: /v1/custom-table/frobnicate"),
    ];
    for (path, raw, status, prefix) in cases {
        let (st, body) = env.post_raw(path, raw);
        assert_eq!(st, *status, "{path} {raw:?} -> {body}");
        assert!(body["error"].as_str().is_some_and(|e| e.starts_with(prefix)), "{path} {raw:?} -> {body}");
    }
    assert!(env.get("/v1/custom-table/sessions").1["sessions"].as_array().unwrap().is_empty());
    assert_eq!(env.get("/v1/metrics").1["total_requests"], 0, "no handler ran with default values");
    // Empty ids answer like the Python handlers.
    let (st, body) = env.get("/v1/players/");
    assert_eq!((st, body["error"].as_str()), (404, Some("Player modeler not available")));
    let (st, body) = env.get("/v1/custom-table/");
    assert_eq!(st, 404);
    assert!(!body["error"].as_str().unwrap().starts_with("Unknown route"), "{body}");
    assert_eq!(route(&env.state, "POST", "/v1/health", "", json!({})).status, 404);
    assert_eq!(route(&env.state, "GET", "/v1/decide", "", Value::Null).status, 404);
}

// =========================================================================
// 9. UI contract: every endpoint the frontend calls is wired with the right method
// =========================================================================

fn floor_char(mut i: usize) -> usize {
    while !APP_JS.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char(mut i: usize) -> usize {
    i = i.min(APP_JS.len());
    while !APP_JS.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// `(method, path)` of every `/v1/...` literal in app.js. POST when the call passes
/// `method: "POST"` or goes through `customApiPost`; template ids become `X`.
fn frontend_routes() -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let bytes = APP_JS.as_bytes();
    let mut i = 0;
    while let Some(off) = APP_JS[i..].find("/v1/") {
        let start = i + off;
        i = start + 4;
        let quote = bytes[start - 1];
        if !matches!(quote, b'"' | b'`' | b'\'') {
            continue; // prose in a comment
        }
        let end = start + APP_JS[start..].find(|c: char| c as u32 == quote as u32 || c == '?').unwrap();
        let mut path = APP_JS[start..end].to_string();
        while let Some(a) = path.find("${") {
            let b = a + path[a..].find('}').unwrap();
            path.replace_range(a..=b, "X");
        }
        let before = &APP_JS[floor_char(start.saturating_sub(61))..start - 1];
        if before.trim_end().ends_with("===") {
            continue; // `endpoint === "/v1/..."` comparison, not a call
        }
        let after = &APP_JS[end..ceil_char(end + 120)];
        let post = before.contains("customApiPost(") || after.contains("method: \"POST\"");
        out.insert((if post { "POST" } else { "GET" }.to_string(), path));
    }
    out
}

#[test]
fn e2e_ui_contract_every_frontend_route_is_wired() {
    let routes = frontend_routes();
    // The complete frontend surface (Mesa HU, Simulador, Solver Lab, Jugadores/Pool, Arena,
    // Estudio, Importador, Capturas/Carpeta, Ajustes de base). A new call must be added here
    // and get a backend route.
    let expected: BTreeSet<(String, String)> = [
        ("GET", "/v1/health"), ("GET", "/v1/metrics"), ("POST", "/v1/table/new"), ("POST", "/v1/table/action"),
        ("POST", "/v1/solve/spot"), ("GET", "/v1/players"), ("GET", "/v1/pool"), ("GET", "/v1/players/X"),
        ("GET", "/v1/benchmarks"), ("POST", "/v1/benchmarks/run"),
        ("GET", "/v1/custom-table/presets"), ("GET", "/v1/custom-table/sessions"), ("GET", "/v1/custom-table/X"),
        ("POST", "/v1/custom-table/create"), ("POST", "/v1/custom-table/next-hand"), ("POST", "/v1/custom-table/action"),
        ("POST", "/v1/custom-table/step"), ("POST", "/v1/custom-table/options"), ("POST", "/v1/custom-table/live-patch"),
        ("POST", "/v1/custom-table/undo"), ("POST", "/v1/custom-table/cards"), ("POST", "/v1/custom-table/showdown"),
        ("POST", "/v1/custom-table/players/add"), ("POST", "/v1/custom-table/players/remove"),
        ("POST", "/v1/custom-table/players/rebuy"), ("POST", "/v1/custom-table/players/swap"),
        ("POST", "/v1/custom-table/players/update"),
        ("POST", "/v1/study/review"), ("GET", "/v1/study/reviews"), ("POST", "/v1/study/reviews/delete"), ("POST", "/v1/history/import"),
        ("GET", "/v1/quick-session/status"), ("POST", "/v1/quick-session/start"),
        ("POST", "/v1/quick-session/analyze-draft"), ("POST", "/v1/quick-session/outcome"),
        ("POST", "/v1/quick-session/end"),
        ("POST", "/v1/vision/screenshot"), ("GET", "/v1/vision/folder/list"), ("POST", "/v1/vision/folder/select"),
        ("POST", "/v1/vision/folder/read"), ("GET", "/v1/settings/database"), ("POST", "/v1/settings/database"),
        ("GET", "/v1/app/update-check"), ("POST", "/v1/app/update-install"),
    ]
    .iter()
    .map(|(m, p)| (m.to_string(), p.to_string()))
    .collect();
    assert_eq!(routes, expected, "frontend API surface changed");

    // Every call must reach a real handler of the native services (never 404 "Unknown route" or
    // 501). The body makes each handler fail fast on validation instead of doing real work.
    let env = TempEnv::new("ui_contract");
    let probe = json!({"session_id": "__contract__", "seat": "x", "action": "__bad__", "deals": "x", "iterations": "x", "board": "",
        "oop_range": "", "ip_range": "", "starting_stack_bb": "x", "text": "", "id": "x", "matchstate": "GARBAGE", "image_base64": "",
        "media_type": "", "seats": "x", "preset": "__none__"});
    for (method, path) in &routes {
        let r = if method == "POST" { route_raw(&env.state, "POST", path, "", probe.to_string().as_bytes()) } else { route(&env.state, "GET", path, "", Value::Null) };
        let err = r.body.get("error").and_then(Value::as_str).unwrap_or("");
        assert!(!err.starts_with("Unknown route") && r.status != 501, "{method} {path} is not wired: {} {}", r.status, r.body);
        if method == "GET" && !path.contains('X') {
            assert_eq!(r.status, 200, "GET {path}: {}", r.body);
        }
    }
}

#[test]
fn e2e_ui_has_no_automatic_folder_analysis() {
    // Policy (PORTING.md): folder screenshots are analyzed only on the explicit
    // "Analizar carpeta" click. No timer or watcher may touch the folder endpoints.
    let analyze = APP_JS.find("async function analyzeScreenshotFolder").expect("analyzeScreenshotFolder");
    let callers: Vec<usize> = APP_JS.match_indices("analyzeScreenshotFolder").map(|(i, _)| i).filter(|&i| i != analyze + 15).collect();
    assert_eq!(callers.len(), 1, "analyzeScreenshotFolder must only be bound to the button");
    let caller_line = APP_JS[..callers[0]].rsplit('\n').next().unwrap();
    assert!(caller_line.contains("btn-cti-folder-analyze") && caller_line.contains("addEventListener(\"click\""), "{caller_line}");
    for (i, _) in APP_JS.match_indices("/v1/vision/folder/read") {
        let func = APP_JS[..i].rfind("function ").map(|f| &APP_JS[f..ceil_char(f + 60)]).unwrap();
        assert!(func.starts_with("function queueAndAnalyzeFolderImages"), "folder/read called outside the explicit batch: {func}");
    }
    for timer in ["setInterval(", "setTimeout("] {
        for (i, _) in APP_JS.match_indices(timer) {
            let window = &APP_JS[i..ceil_char(i + 300)];
            assert!(!window.contains("/v1/vision/") && !window.contains("Folder"), "timer near folder/vision code: {window}");
        }
    }
    assert!(!APP_JS.contains("watch("), "no filesystem watch in the UI");
}

#[test]
fn e2e_ui_batch_analysis_is_bounded_and_runs_only_from_the_two_buttons() {
    // The parallel batch is part of the explicit post-session import and nothing else.
    assert!(APP_JS.contains("const IMPORT_WORKERS = 3;"));
    let function_at = |i: usize| {
        let decl = &APP_JS[APP_JS[..i].rfind("\n  async function ").unwrap()..];
        decl["\n  async function ".len()..decl.find('(').unwrap()].to_string()
    };
    let callers = |what: &str| APP_JS.match_indices(what).map(|(i, _)| function_at(i)).collect::<Vec<_>>();
    assert_eq!(callers("runBounded("), ["runBounded", "analyzeAllImportItems", "queueAndAnalyzeFolderImages"].map(String::from)[..].to_vec());
    assert_eq!(APP_JS.matches("await runBounded(").count(), APP_JS.matches(", IMPORT_WORKERS, ").count(), "every batch is bounded");
    let uses: Vec<&str> = APP_JS.lines().filter(|l| l.contains("analyzeAllImportItems") && !l.contains("async function")).map(str::trim).collect();
    assert_eq!(uses, ["await analyzeAllImportItems();", r#"$("btn-cti-analyze-all").addEventListener("click", analyzeAllImportItems);"#]);
}

#[test]
fn e2e_updates_run_only_on_explicit_clicks() {
    // Policy: no startup check, timer or polling. Each endpoint has one caller function and
    // each of those functions is bound to exactly one button click.
    for (endpoint, func, button) in [
        ("/v1/app/update-check", "openUpdateModal", "btn-check-update"),
        ("/v1/app/update-install", "installUpdate", "btn-update-install"),
    ] {
        assert_eq!(APP_JS.matches(endpoint).count(), 1, "{endpoint} must have a single call site");
        let at = APP_JS.find(endpoint).unwrap();
        let decl = APP_JS[..at].rfind("function ").unwrap();
        assert!(APP_JS[decl..].starts_with(&format!("function {func}(")), "{endpoint} called outside {func}");
        let uses: Vec<usize> = APP_JS.match_indices(func).map(|(i, _)| i).filter(|&i| i != decl + "function ".len()).collect();
        assert_eq!(uses.len(), 1, "{func} must only be bound to its button");
        let line = APP_JS[..uses[0] + func.len()].rsplit('\n').next().unwrap();
        assert!(line.contains(button) && line.contains("addEventListener(\"click\""), "{line}");
    }
}

#[test]
fn e2e_update_routes_validate_and_stay_offline_safe() {
    let env = TempEnv::new("updater");
    let (st, check) = env.get("/v1/app/update-check");
    assert_eq!(st, 200, "{check}");
    assert_keys(&check, &["current_version", "latest_version", "update_available", "no_releases_yet", "check_failed", "offline", "error_detail", "download_url", "releases_url"], "update-check");
    assert_eq!((&check["offline"], &check["update_available"]), (&json!(true), &json!(false)), "tests must not reach the network");
    assert_eq!(check["current_version"], env.get("/v1/health").1["version"]);
    for body in ["", "{}", "{bad", "[1]", r#"{"download_url":"http://github.com/Luk4ConK/poketext/releases/download/v1/a.exe"}"#,
        r#"{"download_url":"https://evil.test/a.exe"}"#] {
        let (st, err) = env.post_raw("/v1/app/update-install", body);
        assert_eq!(st, 400, "{body}: {err}");
        assert!(err["error"].is_string());
    }
}

#[test]
fn e2e_quick_capture_session_accumulates_consecutive_hands_and_resets_cleanly() {
    let env = TempEnv::new("quick_session");

    // 1. Before starting, status is inactive and analyze-draft rejects cleanly.
    let (st, s0) = env.get("/v1/quick-session/status");
    assert_eq!(st, 200);
    assert_eq!(s0["active"], false);
    assert_eq!(s0["history"], json!([]));
    assert!(s0["table"].is_null());
    let (st, err) = env.post("/v1/quick-session/analyze-draft", json!({"draft": {}}));
    assert_eq!(st, 400, "should require active session: {err}");

    // 2. Start a manual session with Standard rake (5% / 2bb) and verify propagation to status & table.
    let (st, started) = env.post(
        "/v1/quick-session/start",
        json!({"name": "Stream Review HU", "rake_pct": 0.05, "rake_cap_bb": 2.0}),
    );
    assert_eq!(st, 200, "start failed: {started}");
    assert_eq!(started["active"], true);
    assert!((f64_of(&started["rake_pct"], "started.rake_pct") - 0.05).abs() < 1e-9);
    assert!((f64_of(&started["rake_cap_bb"], "started.rake_cap_bb") - 2.0).abs() < 1e-9);
    assert_keys(&started["table"], &["table_id", "game_type", "table_format", "small_blind", "big_blind", "rake_pct", "rake_cap_bb", "no_flop_no_drop"], "started.table");
    assert!((f64_of(&started["table"]["rake_pct"], "table.rake_pct") - 0.05).abs() < 1e-9);
    assert!((f64_of(&started["table"]["rake_cap_bb"], "table.rake_cap_bb") - 2.0).abs() < 1e-9);
    assert_eq!(started["history"], json!([]));
    let sid = started["session_id"].as_str().unwrap().to_string();

    // GET /v1/quick-session/status mirrors started rake & table config.
    let (st, st_mid) = env.get("/v1/quick-session/status");
    assert_eq!(st, 200);
    assert!((f64_of(&st_mid["table"]["rake_pct"], "status.table.rake_pct") - 0.05).abs() < 1e-9);
    assert!((f64_of(&st_mid["table"]["rake_cap_bb"], "status.table.rake_cap_bb") - 2.0).abs() < 1e-9);

    // 3. Capture 1 (Hand 1 preflop: Villain opens 2.5bb, Hero in BB with AhKs).
    let draft_h1_pre = json!({
        "street": "preflop",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "button_seat": 0,
        "hero_seat": 1,
        "initial_board": "",
        "initial_pot_bb": 0.0,
        "seats": [
            {"player_id": "Villain_Reg", "stack_bb": 100.0, "hole_cards": "", "street_bet_bb": 2.5, "status": "active"},
            {"player_id": "Hero_Manual", "stack_bb": 100.0, "hole_cards": "AhKs", "street_bet_bb": 1.0, "status": "active"}
        ]
    });
    let (st, r1) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_h1_pre}),
    );
    assert_eq!(st, 200, "capture 1 failed: {r1}");
    assert_eq!(r1["continued_same_hand"], false);
    assert_eq!(r1["session"]["captures_count"], 1);
    assert_eq!(r1["session"]["hands_count"], 1);
    assert_eq!(r1["session"]["table"]["table_format"], "heads_up");
    assert!((f64_of(&r1["session"]["table"]["rake_pct"], "r1.table.rake_pct") - 0.05).abs() < 1e-9);
    assert!((f64_of(&r1["session"]["table"]["rake_cap_bb"], "r1.table.rake_cap_bb") - 2.0).abs() < 1e-9);
    assert_finite_strategy(&r1["advisor"]["strategy"], "quick_session capture 1");
    assert_tier_labeled(&r1["advisor"]["engine_tier"], "quick_session capture 1");
    assert_keys(
        &r1["active_villain"],
        &["player_id", "hands_played", "dominant_archetype", "hud_stats", "drift_alert", "session_net_bb", "big_pots_lost", "table_format", "rnr_active", "rnr_p", "rnr_reason", "node_key"],
        "r1.active_villain",
    );
    assert_eq!(r1["active_villain"]["player_id"], "Villain_Reg");
    assert_eq!(r1["active_villain"]["table_format"], "heads_up");
    assert_keys(
        &r1["history_entry"],
        &["capture_index", "hand_number", "continued_same_hand", "street", "hero_cards", "board", "pot_bb", "effective_stack_bb", "recommended_action", "recommended_amount_bb", "engine_tier", "villain_id", "outcome"],
        "r1.history_entry",
    );
    assert_eq!(r1["session"]["history"].as_array().unwrap().len(), 1);
    assert_eq!(r1["session"]["history"][0]["hand_number"], 1);
    assert_eq!(r1["session"]["history"][0]["street"], "preflop");

    // 4. Capture 2 (Hand 1 flop: same hero cards + flop board -> continues SAME hand, hands_count stays 1).
    let draft_h1_flop = json!({
        "street": "flop",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "button_seat": 0,
        "hero_seat": 1,
        "initial_board": "Ac7d2s",
        "initial_pot_bb": 5.0,
        "seats": [
            {"player_id": "Villain_Reg", "stack_bb": 97.5, "hole_cards": "", "street_bet_bb": 0.0, "status": "active"},
            {"player_id": "Hero_Manual", "stack_bb": 97.5, "hole_cards": "AhKs", "street_bet_bb": 0.0, "status": "active"}
        ]
    });
    let (st, r2) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_h1_flop}),
    );
    assert_eq!(st, 200, "capture 2 failed: {r2}");
    assert_eq!(r2["continued_same_hand"], true);
    assert_eq!(r2["session"]["captures_count"], 2);
    assert_eq!(r2["session"]["hands_count"], 1);
    assert_finite_strategy(&r2["advisor"]["strategy"], "quick_session capture 2");
    let h2 = r2["session"]["history"].as_array().unwrap();
    assert_eq!(h2.len(), 2);
    assert_eq!(h2[0]["street"], "flop");
    assert_eq!(h2[0]["continued_same_hand"], true);
    assert_eq!(h2[0]["board"], json!(["Ac", "7d", "2s"]));
    assert_eq!(h2[1]["street"], "preflop");

    // 5. Capture 3 (Hand 2 preflop with a new player joining and shifted seat rotation:
    //    Villain_Reg moves to seat 2, New_Fish joins seat 0, Hero at seat 1 -> hands_count becomes 2,
    //    Villain_Reg keeps accumulated count = 2 by player_id, New_Fish starts at 1).
    let draft_h2_pre = json!({
        "street": "preflop",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "button_seat": 2,
        "hero_seat": 1,
        "initial_board": "",
        "initial_pot_bb": 0.0,
        "seats": [
            {"player_id": "New_Fish", "stack_bb": 80.0, "hole_cards": "", "street_bet_bb": 2.5, "status": "active"},
            {"player_id": "Hero_Manual", "stack_bb": 105.0, "hole_cards": "QdQc", "street_bet_bb": 1.0, "status": "active"},
            {"player_id": "Villain_Reg", "stack_bb": 95.0, "hole_cards": "", "street_bet_bb": 2.5, "status": "active"}
        ]
    });
    let (st, r3) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_h2_pre}),
    );
    assert_eq!(st, 200, "capture 3 failed: {r3}");
    assert_eq!(r3["continued_same_hand"], false);
    assert_eq!(r3["session"]["captures_count"], 3);
    assert_eq!(r3["session"]["hands_count"], 2);
    assert_eq!(r3["session"]["game_type"], "nlhe_6max");
    assert_eq!(r3["session"]["table"]["table_format"], "6max");
    let h3 = r3["session"]["history"].as_array().unwrap();
    assert_eq!(h3.len(), 3);
    assert_eq!(h3[0]["hand_number"], 2);
    assert_eq!(h3[0]["hero_cards"], json!(["Qd", "Qc"]));
    let players = r3["session"]["players"].as_array().unwrap();
    let villain_row = players
        .iter()
        .find(|p| p["player_id"] == "Villain_Reg")
        .expect("Villain_Reg should keep accumulated profile across rotation/join");
    assert_eq!(villain_row["hands_played"], 2);
    assert!(villain_row.get("rnr_p").and_then(Value::as_f64).is_some());
    assert!(villain_row.get("table_format").and_then(Value::as_str).is_some());
    let fish_row = players
        .iter()
        .find(|p| p["player_id"] == "New_Fish")
        .expect("New_Fish should be tracked on join");
    assert_eq!(fish_row["hands_played"], 1);

    // Main SQLite DB and live custom-table sessions must remain completely untouched.
    let (st, main_players) = env.get("/v1/players");
    assert_eq!(st, 200);
    assert_eq!(main_players["players"].as_array().unwrap().len(), 0);
    let (st, live_tables) = env.get("/v1/custom-table/sessions");
    assert_eq!(st, 200);
    assert_eq!(live_tables["sessions"].as_array().unwrap().len(), 0);

    // 6. End session -> resets cleanly to zero (including history & table).
    let (st, ended) = env.post("/v1/quick-session/end", json!({}));
    assert_eq!(st, 200);
    assert_eq!(ended["active"], false);
    assert_eq!(ended["hands_count"], 2);
    assert_eq!(ended["history"], json!([]));
    let (st, s_after) = env.get("/v1/quick-session/status");
    assert_eq!(st, 200);
    assert_eq!(s_after["active"], false);
    assert_eq!(s_after["players"].as_array().unwrap().len(), 0);
    assert_eq!(s_after["history"].as_array().unwrap().len(), 0);
    assert!(s_after["table"].is_null());

    // 7. Start a zero-rake session ("Sin rake (0%)") and confirm rake stays 0.0 / 0.0 through analyze-draft.
    let (st, z_start) = env.post(
        "/v1/quick-session/start",
        json!({"name": "Home Game 0%", "rake_pct": 0.0, "rake_cap_bb": 0.0}),
    );
    assert_eq!(st, 200);
    assert_eq!(z_start["rake_pct"], 0.0);
    assert_eq!(z_start["rake_cap_bb"], 0.0);
    assert_eq!(z_start["table"]["rake_pct"], 0.0);
    assert_eq!(z_start["table"]["rake_cap_bb"], 0.0);
    let z_sid = z_start["session_id"].as_str().unwrap().to_string();
    let (st, z_r1) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": z_sid, "draft": draft_h1_pre}),
    );
    assert_eq!(st, 200, "zero-rake capture failed: {z_r1}");
    assert_eq!(z_r1["session"]["rake_pct"], 0.0);
    assert_eq!(z_r1["session"]["rake_cap_bb"], 0.0);
    assert_eq!(z_r1["session"]["table"]["rake_pct"], 0.0);
    assert_eq!(z_r1["session"]["table"]["rake_cap_bb"], 0.0);
    let (st, _) = env.post("/v1/quick-session/end", json!({}));
    assert_eq!(st, 200);
}

#[test]
fn e2e_quick_capture_hand_outcomes_update_modeler_and_close_hands() {
    let env = TempEnv::new("quick_session_outcomes");

    // 1. Outcome without active session or before any hand fails cleanly with 400.
    assert_eq!(
        env.post("/v1/quick-session/outcome", json!({"outcome": "won"})).0,
        400
    );
    let (st, started) = env.post(
        "/v1/quick-session/start",
        json!({"name": "Outcome Test HU", "rake_pct": 0.05, "rake_cap_bb": 2.0}),
    );
    assert_eq!(st, 200, "start failed: {started}");
    let sid = started["session_id"].as_str().unwrap().to_string();
    assert_eq!(
        env.post("/v1/quick-session/outcome", json!({"session_id": sid, "outcome": "won"})).0,
        400
    );

    // 2. Analyze Hand 1 on the flop (Hero AhKs vs Villain_Tilt, pot 10bb).
    let draft_flop = json!({
        "street": "flop",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "button_seat": 0,
        "hero_seat": 1,
        "initial_board": "Ac7d2s",
        "initial_pot_bb": 10.0,
        "seats": [
            {"player_id": "Villain_Tilt", "stack_bb": 95.0, "hole_cards": "", "street_bet_bb": 5.0, "status": "active"},
            {"player_id": "Hero_Manual", "stack_bb": 95.0, "hole_cards": "AhKs", "street_bet_bb": 0.0, "status": "active"}
        ]
    });
    let (st, r1) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_flop}),
    );
    assert_eq!(st, 200, "hand 1 flop failed: {r1}");
    assert_eq!(r1["session"]["current_hand"]["hand_number"], 1);
    assert_eq!(r1["session"]["current_hand"]["closed"], false);

    // Invalid outcome string is rejected with 400.
    assert_eq!(
        env.post("/v1/quick-session/outcome", json!({"session_id": sid, "outcome": "invalid"})).0,
        400
    );

    // 3. Report Hand 1 WON at showdown (+30bb big pot -> villain loses big pot, WTSD > 0).
    let (st, o1) = env.post(
        "/v1/quick-session/outcome",
        json!({
            "session_id": sid,
            "hand_number": 1,
            "outcome": "won",
            "net_bb": 30.0,
            "went_to_showdown": true
        }),
    );
    assert_eq!(st, 200, "outcome won failed: {o1}");
    assert_eq!(o1["hand_number"], 1);
    assert_eq!(o1["outcome"]["outcome"], "won");
    assert!((f64_of(&o1["outcome"]["net_bb"], "o1.net_bb") - 30.0).abs() < 1e-6);
    assert_eq!(o1["outcome"]["went_to_showdown"], true);
    assert_eq!(o1["session"]["current_hand"]["closed"], true);
    assert_eq!(o1["session"]["results_summary"]["resolved_hands"], 1);
    assert_eq!(o1["session"]["results_summary"]["won"], 1);
    assert_eq!(o1["session"]["results_summary"]["showdowns"], 1);
    assert!((f64_of(&o1["session"]["results_summary"]["net_bb"], "rs.net_bb") - 30.0).abs() < 1e-6);
    assert_eq!(o1["active_villain"]["player_id"], "Villain_Tilt");
    assert_eq!(o1["active_villain"]["hands_played"], 1);
    assert_eq!(o1["active_villain"]["big_pots_lost"], 1);
    assert!(f64_of(&o1["active_villain"]["session_net_bb"], "v.pnl") <= -30.0);
    assert!(f64_of(&o1["active_villain"]["hud_stats"]["wtsd"], "v.wtsd") > 0.5);
    assert_eq!(o1["session"]["history"][0]["outcome"]["outcome"], "won");

    // 4. Correct Hand 1 to LOST (-12bb at showdown): DB rebuilds with zero duplicate hands.
    let (st, o1_fix) = env.post(
        "/v1/quick-session/outcome",
        json!({
            "session_id": sid,
            "hand_number": 1,
            "outcome": "lost",
            "net_bb": 12.0,
            "went_to_showdown": true
        }),
    );
    assert_eq!(st, 200, "outcome correction failed: {o1_fix}");
    assert_eq!(o1_fix["outcome"]["outcome"], "lost");
    assert!((f64_of(&o1_fix["outcome"]["net_bb"], "o1_fix.net_bb") - (-12.0)).abs() < 1e-6);
    assert_eq!(o1_fix["session"]["results_summary"]["won"], 0);
    assert_eq!(o1_fix["session"]["results_summary"]["lost"], 1);
    assert_eq!(o1_fix["active_villain"]["hands_played"], 1, "correction must never double-count hands");
    assert_eq!(o1_fix["active_villain"]["big_pots_lost"], 0, "big_pots_lost must reset on correction");
    assert!(f64_of(&o1_fix["active_villain"]["session_net_bb"], "v.pnl_fix") > 0.0);

    // 5. Because Hand 1 is closed, even a capture with the same Hero cards (AhKs) on a Turn board
    //    must start Hand #2 cleanly instead of merging into Hand #1.
    let draft_turn_same_cards = json!({
        "street": "turn",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "button_seat": 0,
        "hero_seat": 1,
        "initial_board": "Ac7d2s9h",
        "initial_pot_bb": 14.0,
        "seats": [
            {"player_id": "Villain_Tilt", "stack_bb": 88.0, "hole_cards": "", "street_bet_bb": 7.0, "status": "active"},
            {"player_id": "Hero_Manual", "stack_bb": 88.0, "hole_cards": "AhKs", "street_bet_bb": 0.0, "status": "active"}
        ]
    });
    let (st, r2) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_turn_same_cards}),
    );
    assert_eq!(st, 200, "hand 2 failed: {r2}");
    assert_eq!(r2["continued_same_hand"], false, "closed hand must force a brand new hand");
    assert_eq!(r2["session"]["hands_count"], 2);
    assert_eq!(r2["session"]["current_hand"]["hand_number"], 2);
    assert_eq!(r2["session"]["current_hand"]["closed"], false);

    // 6. Report Hand 2 FOLDED (auto-estimated net_bb <= 0, no showdown).
    let (st, o2) = env.post(
        "/v1/quick-session/outcome",
        json!({"session_id": sid, "outcome": "folded"}),
    );
    assert_eq!(st, 200, "outcome folded failed: {o2}");
    assert_eq!(o2["hand_number"], 2);
    assert_eq!(o2["outcome"]["outcome"], "folded");
    assert_eq!(o2["outcome"]["went_to_showdown"], false);
    assert!(f64_of(&o2["outcome"]["net_bb"], "o2.net_bb") <= 0.0);
    assert_eq!(o2["session"]["results_summary"]["resolved_hands"], 2);
    assert_eq!(o2["session"]["results_summary"]["folded"], 1);
    assert_eq!(o2["session"]["results_summary"]["lost"], 1);
    assert_eq!(o2["session"]["results_summary"]["showdowns"], 1);

    // 7. Hand 3 WON without showdown -> villain fold recorded cleanly, session ends with full summary.
    let (st, r3) = env.post(
        "/v1/quick-session/analyze-draft",
        json!({"session_id": sid, "draft": draft_flop}),
    );
    assert_eq!(st, 200, "hand 3 failed: {r3}");
    assert_eq!(r3["session"]["hands_count"], 3);
    let (st, o3) = env.post(
        "/v1/quick-session/outcome",
        json!({"session_id": sid, "outcome": "won", "net_bb": 15.0, "went_to_showdown": false}),
    );
    assert_eq!(st, 200, "hand 3 won no-sd failed: {o3}");
    assert_eq!(o3["outcome"]["went_to_showdown"], false);
    assert_eq!(o3["session"]["results_summary"]["resolved_hands"], 3);
    assert_eq!(o3["session"]["results_summary"]["won"], 1);
    assert_eq!(o3["session"]["results_summary"]["showdowns"], 1);

    // Main SQLite DB remains isolated and untouched.
    assert_eq!(env.get("/v1/players").1["players"].as_array().unwrap().len(), 0);

    let (st, ended) = env.post("/v1/quick-session/end", json!({}));
    assert_eq!(st, 200);
    assert_eq!(ended["results_summary"]["resolved_hands"], 3);
    let (st, after) = env.get("/v1/quick-session/status");
    assert_eq!(st, 200);
    assert_eq!(after["results_summary"]["resolved_hands"], 0);
    assert!(after["current_hand"].is_null());
}
