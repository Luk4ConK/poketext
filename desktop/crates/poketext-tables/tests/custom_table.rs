//! Port of tests/test_custom_table.py (stub Decider instead of the DCFR router; the
//! "HTTP endpoints" test drives the same routes through `CustomTableManager::dispatch`).
//! The folded-dead-money case lives in the crate's unit tests (needs private access).

mod common;

use std::collections::HashSet;
use std::sync::Arc;

use common::{stub, MemoryStore, StubModel};
use poketext_core::{HandStore, PoketextError};
use poketext_tables::CustomTableManager;
use serde_json::{json, Value};

fn make_manager(db: Option<Arc<MemoryStore>>) -> CustomTableManager {
    let store: Option<Arc<dyn HandStore>> = db.map(|d| d as Arc<dyn HandStore>);
    CustomTableManager::new(stub(), Some(stub()), Some(Arc::new(StubModel)), store, 2026)
}

fn sid(t: &Value) -> String {
    t["session_id"].as_str().unwrap().to_string()
}

fn approx(a: &Value, b: f64) {
    let x = a.as_f64().unwrap_or(f64::NAN);
    assert!((x - b).abs() < 0.005, "{x} != {b}");
}

#[test]
fn dynamic_add_remove_up_to_9_players_and_positions() {
    let mgr = make_manager(None);
    let mut tbl = mgr.create_table(&json!({"preset": "hu_100bb"})).unwrap();
    let id = sid(&tbl);
    assert_eq!(tbl["num_seats"], 2);
    for i in 3..10 {
        tbl = mgr
            .add_player(&id, &json!({"player_id": format!("Added_{i}"), "controller": "bot_tag", "stack_bb": 100.0 + i as f64 * 5.0, "redeal": true}))
            .unwrap();
        assert_eq!(tbl["num_seats"], i);
    }
    let positions: Vec<&str> = tbl["seats"].as_array().unwrap().iter().map(|s| s["position"].as_str().unwrap()).collect();
    assert_eq!(positions, ["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"]);
    let err = mgr.add_player(&id, &json!({"player_id": "TooMany", "controller": "manual"})).unwrap_err();
    assert!(matches!(err, PoketextError::InvalidInput(_)));
    let tbl = mgr.remove_player(&id, 4, true, false).unwrap();
    assert_eq!(tbl["num_seats"], 8);
}

#[test]
fn manual_6max_simulation_board_undo_showdown_and_db() {
    let db = Arc::new(MemoryStore::default());
    let mgr = make_manager(Some(db.clone()));
    let tbl = mgr.create_table(&json!({"preset": "sixmax_manual"})).unwrap();
    let id = sid(&tbl);
    assert_eq!(tbl["num_seats"], 6);
    assert_eq!(tbl["deck_mode"], "manual");
    assert_eq!(tbl["awaiting_cards"], "hero_cards");

    let tbl = mgr.set_cards(&id, &json!({"target": "hero_cards", "cards": ["As", "Ks"]})).unwrap();
    assert!(tbl["awaiting_cards"].is_null());
    assert_eq!(tbl["seats"][0]["cards"], json!(["As", "Ks"]));
    assert_eq!(tbl["actor_seat"], 3); // UTG acts first preflop

    let act = |a: &str, amt: f64| mgr.apply_action(&id, a, amt, None, None, None).unwrap();
    let tbl = act("raise", 3.0);
    assert_eq!(tbl["actor_seat"], 4);
    let tbl = mgr.undo(&id).unwrap();
    assert_eq!(tbl["actor_seat"], 3);
    act("raise", 3.0);
    act("fold", 0.0); // HJ
    let tbl = act("fold", 0.0); // CO
    assert_eq!(tbl["actor_seat"], 0);
    assert_eq!(tbl["advisor"]["engine_tier"], "stub_preflop");

    act("call", 3.0); // Hero
    act("fold", 0.0); // SB
    let tbl = act("fold", 0.0); // BB
    assert_eq!(tbl["street"], "flop");
    assert_eq!(tbl["awaiting_cards"], "flop");

    let err = mgr.set_cards(&id, &json!({"target": "flop", "cards": ["As", "7d", "2c"]})).unwrap_err();
    assert!(matches!(err, PoketextError::InvalidInput(_)));
    let tbl = mgr.set_cards(&id, &json!({"target": "flop", "cards": ["Ah", "7d", "2c"]})).unwrap();
    assert!(tbl["awaiting_cards"].is_null());
    assert_eq!(tbl["board"], json!(["Ah", "7d", "2c"]));
    assert_eq!(tbl["actor_seat"], 3);

    let tbl = act("check", 0.0);
    assert_eq!(tbl["actor_seat"], 0);
    assert_eq!(tbl["advisor"]["engine_tier"], "stub_flop");
    let tbl = act("check", 0.0);
    assert_eq!(tbl["awaiting_cards"], "turn");
    mgr.set_cards(&id, &json!({"target": "turn", "cards": ["9s"]})).unwrap();
    act("check", 0.0);
    let tbl = act("check", 0.0);
    assert_eq!(tbl["awaiting_cards"], "river");
    mgr.set_cards(&id, &json!({"target": "river", "cards": ["3d"]})).unwrap();
    let tbl = act("check", 0.0);
    assert_eq!(tbl["advisor"]["engine_tier"], "stub_river");
    let tbl = act("check", 0.0);
    assert_eq!(tbl["awaiting_cards"], "showdown");

    let tbl = mgr.resolve_showdown(&id, &json!({"seat_cards": {"3": ["Qh", "Qd"]}})).unwrap();
    assert_eq!(tbl["finished"], true);
    assert!(tbl["seats"][0]["net_bb_last_hand"].as_f64().unwrap() > 0.0);
    assert!(tbl["winner_summary"].as_str().unwrap().contains("Hero_MesaReal"));
    // Opponent cards flip at showdown, folded seats stay hidden/None.
    assert_eq!(tbl["seats"][3]["cards"], json!(["Qh", "Qd"]));

    assert!(db.hands_played("Jugador_UTG") >= 1);
    let hands = db.hands.lock();
    let h = hands.last().unwrap();
    assert_eq!(h.final_street, "river");
    assert!(h.went_to_showdown);
    assert_eq!(h.hero_id, "Hero_MesaReal");
    assert_eq!(h.board, vec!["Ah", "7d", "2c", "9s", "3d"]);
    assert_eq!(h.showdowns.as_ref().unwrap().len(), 2);
    assert_eq!(db.tables.lock()[0].game_type, "nlhe_6max");
}

#[test]
fn exact_3way_side_pot_settlement_with_unequal_stacks() {
    let mgr = make_manager(None);
    let tbl = mgr
        .create_table(&json!({
            "name": "SidePot Test",
            "deck_mode": "manual",
            "rake_pct": 0.0,
            "button_seat": 0,
            "hero_seat": 0,
            "initial_board": ["2c", "5d", "9h", "Js", "3c"],
            "initial_pot_bb": 0.0,
            "seats": [
                {"player_id": "Short_AA", "controller": "human", "stack_bb": 20.0, "hole_cards": ["As", "Ah"]},
                {"player_id": "Med_KK", "controller": "manual", "stack_bb": 50.0, "hole_cards": ["Ks", "Kh"]},
                {"player_id": "Deep_QQ", "controller": "manual", "stack_bb": 100.0, "hole_cards": ["Qs", "Qh"]},
            ],
        }))
        .unwrap();
    let id = sid(&tbl);
    assert_eq!(tbl["actor_seat"], 1);
    mgr.apply_action(&id, "all_in", 50.0, None, None, None).unwrap();
    mgr.apply_action(&id, "all_in", 100.0, None, None, None).unwrap();
    let tbl = mgr.apply_action(&id, "call", 20.0, None, None, None).unwrap();
    assert_eq!(tbl["finished"], true);
    approx(&tbl["seats"][0]["stack_bb"], 60.0);
    approx(&tbl["seats"][1]["stack_bb"], 60.0);
    approx(&tbl["seats"][2]["stack_bb"], 50.0);
    assert_eq!(tbl["side_pots"].as_array().unwrap().len(), 2);
    assert_eq!(tbl["side_pots"][0]["name"], "Main Pot");
    assert_eq!(tbl["side_pots"][1]["winners"], json!(["Med_KK"]));
    assert_eq!(tbl["can_undo"], false);
}

#[test]
fn manual_sidepot_winner_and_straddle_flag() {
    let mgr = make_manager(None);
    let t3 = mgr
        .create_table(&json!({
            "deck_mode": "manual",
            "rake_pct": 0.0,
            "straddle": true,
            "initial_board": ["2c", "5d", "9h", "Js", "3c"],
            "initial_pot_bb": 0.0,
            "seats": [
                {"player_id": "P0_Short", "controller": "human", "stack_bb": 20.0, "hole_cards": ["As", "Ah"]},
                {"player_id": "P1_Med", "controller": "manual", "stack_bb": 50.0},
                {"player_id": "P2_Deep", "controller": "manual", "stack_bb": 100.0},
            ],
        }))
        .unwrap();
    assert_eq!(t3["straddle_active"], false);
    let id = sid(&t3);
    mgr.apply_action(&id, "all_in", 50.0, None, None, None).unwrap();
    mgr.apply_action(&id, "all_in", 100.0, None, None, None).unwrap();
    let t3 = mgr.apply_action(&id, "call", 20.0, None, None, None).unwrap();
    assert_eq!(t3["awaiting_cards"], "showdown");
    let t3 = mgr.resolve_showdown(&id, &json!({"winner_seat": 0})).unwrap();
    assert_eq!(t3["finished"], true);
    let total: f64 = t3["seats"].as_array().unwrap().iter().map(|s| s["stack_bb"].as_f64().unwrap()).sum();
    assert!((total - 170.0).abs() < 0.01, "{total}");
}

#[test]
fn strict_fog_of_war_and_continuous_step_simulation() {
    let mgr = make_manager(None);
    let tbl = mgr.create_table(&json!({"preset": "live_6max_autopilot"})).unwrap();
    let id = sid(&tbl);
    assert_eq!(tbl["step_mode"], true);
    assert_eq!(tbl["pending_bot_step"], true);
    for s in tbl["seats"].as_array().unwrap() {
        if s["is_hero"] == true {
            assert_eq!(s["cards"].as_array().unwrap().len(), 2);
            assert_ne!(s["cards"], json!(["??", "??"]));
        } else {
            assert_eq!(s["cards"], json!(["??", "??"]));
            assert_eq!(s["has_known_cards"], false);
        }
        // Profiles come from the opponent model.
        assert_eq!(s["profile"]["hands_played"], 7);
        assert_eq!(s["profile"]["vpip"], 0.235);
    }
    // Opponent cards are never visible in used_cards before showdown.
    assert_eq!(tbl["used_cards"].as_array().unwrap().len(), 2);

    let err = mgr.update_player(&id, 1, &json!({"hole_cards": ["2c", "2d"]})).unwrap_err();
    assert!(matches!(err, PoketextError::InvalidInput(_)));

    let prev = tbl["actions"].as_array().unwrap().len();
    let tbl = mgr.step_simulation(&id, false, false).unwrap();
    assert_eq!(tbl["actions"].as_array().unwrap().len(), prev + 1);
    assert!(!tbl["last_acted_seat"].is_null());
    assert!(tbl["event_feed"].as_array().unwrap().len() >= 2);

    let mut tbl = mgr.update_options(&id, &json!({"hero_autopilot": true})).unwrap();
    assert_eq!(tbl["hero_autopilot"], true);
    let mut saw_finish = false;
    for _ in 0..60 {
        tbl = mgr.step_simulation(&id, true, false).unwrap();
        if tbl["finished"] == true {
            saw_finish = true;
        }
        if tbl["hand_number"].as_i64().unwrap() >= 2 {
            break;
        }
    }
    assert!(saw_finish || tbl["hand_number"].as_i64().unwrap() >= 2);
    assert!(tbl["hand_number"].as_i64().unwrap() >= 2);
}

#[test]
fn custom_table_routes_end_to_end() {
    let db = Arc::new(MemoryStore::default());
    let mgr = make_manager(Some(db.clone()));
    let post = |route: &str, body: Value| mgr.dispatch(route, &body).unwrap();

    let presets = mgr.list_presets();
    assert!(presets.get("sixmax_manual").is_some());
    assert!(presets.get("ninemax_fullring").is_some());

    let tbl = post("/v1/custom-table/create", json!({"preset": "sixmax_manual"}));
    let id = sid(&tbl);
    assert_eq!(tbl["num_seats"], 6);
    assert_eq!(tbl["awaiting_cards"], "hero_cards");

    let tbl = post("players/add", json!({"session_id": id, "player_id": "Extra_7", "controller": "manual", "stack_bb": 130.0, "redeal": true}));
    assert_eq!(tbl["num_seats"], 7);

    let tbl = post("players/update", json!({"session_id": id, "seat": 1, "player_id": "Shark_SB", "stack_bb": 200.0}));
    assert_eq!(tbl["seats"][1]["player_id"], "Shark_SB");

    let tbl = post("cards", json!({"session_id": id, "target": "hero_cards", "auto_deal": true}));
    assert!(tbl["awaiting_cards"].is_null());

    let actor_before = tbl["actor_seat"].clone();
    let tbl = post("action", json!({"session_id": id, "action": "fold", "amount": 0.0}));
    assert_eq!(tbl["can_undo"], true);
    let tbl = post("undo", json!({"session_id": id}));
    assert_eq!(tbl["actor_seat"], actor_before);

    let tbl = post("players/remove", json!({"session_id": id, "seat": 6, "redeal": true}));
    assert_eq!(tbl["num_seats"], 6);

    let tbl = post("next-hand", json!({"session_id": id, "deck_mode": "auto"}));
    assert_eq!(tbl["button_seat"], 1);

    let sessions = mgr.list_sessions();
    assert!(sessions.as_array().unwrap().iter().any(|x| x["session_id"] == id.as_str()));

    let hand_before = tbl["hand_number"].as_i64().unwrap();
    let patched = post(
        "live-patch",
        json!({
            "session_id": id,
            "apply_mode": "next_hand",
            "rules": {"ante": 0.2, "rake_pct": 0.04},
            "add_players": [{"player_id": "Bot_Joiner", "controller": "bot_lag", "stack_bb": 140.0}],
            "update_seats": [{"seat": 2, "add_bb": 25.0}],
        }),
    );
    assert_eq!(patched["hand_number"], hand_before);
    assert_eq!(patched["num_seats"], 7);
    assert_eq!(patched["seats"][6]["waiting_for_next_hand"], true);
    approx(&patched["pending_rules"]["ante"], 0.2);
    assert!(patched["state_version"].as_i64() > tbl["state_version"].as_i64());
    let changes: Vec<&str> = patched["applied_changes"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert!(changes.contains(&"queued:ante=0.2"), "{changes:?}");
    assert!(changes.contains(&"add_player=Bot_Joiner"), "{changes:?}");

    let so = post("players/sit-out", json!({"session_id": id, "seat": 3, "sitting_out": true}));
    assert_eq!(so["seats"][3]["sitting_out"], true);
    assert_eq!(so["hand_number"], hand_before);

    let rb = post("players/rebuy", json!({"session_id": id, "seat": 4, "set_stack_bb": 175.0, "apply_mode": "immediate"}));
    approx(&rb["seats"][4]["stack_bb"], 175.0);
    assert_eq!(rb["hand_number"], hand_before);

    let sw = post(
        "players/swap",
        json!({"session_id": id, "seat": 5, "player_id": "Swapped_Reg", "controller": "bot_tag", "stack_bb": 120.0, "apply_mode": "next_hand"}),
    );
    assert_eq!(sw["hand_number"], hand_before);

    let nxt = post("next-hand", json!({"session_id": id}));
    assert_eq!(nxt["hand_number"], hand_before + 1);
    approx(&nxt["ante"], 0.2);
    assert_eq!(nxt["pending_rules"], json!({}));
    assert_eq!(nxt["seats"][5]["player_id"], "Swapped_Reg");
    assert_eq!(nxt["seats"][6]["waiting_for_next_hand"], false);
    assert_eq!(nxt["seats"][3]["in_hand"], false);
    assert_eq!(nxt["seats"][3]["position"], "OUT");

    // Error mapping like api.py: unknown session / missing key -> 404, bad input -> 400.
    assert_eq!(mgr.dispatch("undo", &json!({"session_id": "nope"})).unwrap_err().http_status(), 404);
    assert_eq!(mgr.dispatch("undo", &json!({})).unwrap_err().http_status(), 404);
    assert_eq!(mgr.dispatch("players/remove", &json!({"session_id": id, "seat": 42})).unwrap_err().http_status(), 400);
    assert_eq!(mgr.dispatch("bogus", &json!({})).unwrap_err().http_status(), 404);
    assert!(mgr.remove_session(&id));
    assert!(!mgr.has_session(&id));
}

#[test]
fn non_blocking_mid_hand_mutations_and_seat_lifecycle() {
    let mgr = make_manager(None);
    let tbl = mgr.create_table(&json!({"preset": "sixmax_mixed", "step_mode": true, "dynamic_ecosystem": false})).unwrap();
    let id = sid(&tbl);
    let h0 = tbl["hand_number"].as_i64().unwrap();
    let v0 = tbl["state_version"].as_i64().unwrap();
    assert_eq!(tbl["num_seats"], 6);

    let tbl = mgr.step_simulation(&id, false, false).unwrap();
    assert_eq!(tbl["hand_number"], h0);
    let actions_before = tbl["actions"].as_array().unwrap().len();

    let tbl = mgr.add_player(&id, &json!({"player_id": "MidJoin_7", "controller": "bot_lag", "stack_bb": 130.0})).unwrap();
    assert_eq!(tbl["hand_number"], h0);
    assert_eq!(tbl["actions"].as_array().unwrap().len(), actions_before);
    assert_eq!(tbl["num_seats"], 7);
    assert_eq!(tbl["seats"][6]["waiting_for_next_hand"], true);
    assert_eq!(tbl["seats"][6]["in_hand"], false);
    assert_eq!(tbl["seats"][6]["position"], "WAIT");

    let tbl = mgr.remove_player(&id, 5, false, false).unwrap();
    assert_eq!(tbl["hand_number"], h0);
    assert_eq!(tbl["num_seats"], 7);
    assert_eq!(tbl["seats"][5]["leave_after_hand"], true);

    let patched = mgr
        .live_patch(
            &id,
            &json!({
                "apply_mode": "next_hand",
                "rules": {"small_blind": 1.0, "big_blind": 2.0, "ante": 0.25, "straddle": true},
                "update_seats": [
                    {"seat": 4, "sitting_out": true},
                    {"seat": 2, "add_bb": 40.0},
                    {"seat": 6, "stack_bb": 160.0},
                ],
                "swap_seats": [
                    {"seat": 3, "player_id": "Fresh_Whale", "controller": "bot_calling_station", "stack_bb": 85.0}
                ],
            }),
        )
        .unwrap();
    assert_eq!(patched["hand_number"], h0);
    assert_eq!(patched["actions"].as_array().unwrap().len(), actions_before);
    assert!(patched["state_version"].as_i64().unwrap() > v0);
    approx(&patched["seats"][6]["stack_bb"], 160.0);
    assert_eq!(patched["seats"][4]["sitting_out"], true);
    assert_eq!(patched["seats"][3]["pending_replacement"]["player_id"], "Fresh_Whale");
    approx(&patched["pending_rules"]["big_blind"], 2.0);

    if let Some(actor_now) = patched["actor_seat"].as_i64() {
        let n = patched["num_seats"].as_i64().unwrap();
        let wrong = (actor_now + 1) % n;
        let err = mgr.apply_action(&id, "fold", 0.0, None, None, Some(wrong)).unwrap_err();
        assert!(matches!(err, PoketextError::InvalidInput(_)));
        let res = mgr.apply_action(&id, "fold", 0.0, None, Some(3450.0), Some(actor_now)).unwrap();
        assert_eq!(res["hand_number"], h0);
        let logs = mgr.action_logs(&id).unwrap();
        // The hero's own fold is logged first; later bot actions may follow in non-step mode.
        assert!(logs.iter().any(|l| (l["decision_time_ms"].as_f64().unwrap() - 3450.0).abs() < 0.1));
    }

    let h2 = mgr.next_hand(&id, None).unwrap();
    assert_eq!(h2["hand_number"], h0 + 1);
    assert_eq!(h2["num_seats"], 6);
    approx(&h2["small_blind"], 1.0);
    approx(&h2["big_blind"], 2.0);
    approx(&h2["ante"], 0.25);
    assert_eq!(h2["straddle_active"], true);
    assert_eq!(h2["pending_rules"], json!({}));
    assert_eq!(h2["seats"][3]["player_id"], "Fresh_Whale");
    assert_eq!(h2["seats"][4]["sitting_out"], true);
    assert_eq!(h2["seats"][4]["in_hand"], false);
    assert!(h2["seats"][4]["cards"].is_null());
    assert_eq!(h2["seats"][4]["position"], "OUT");
    assert_eq!(h2["seats"][5]["player_id"], "MidJoin_7");
    assert_eq!(h2["seats"][5]["in_hand"], true);
    assert_eq!(h2["seats"][5]["waiting_for_next_hand"], false);
}

#[test]
fn dynamic_ecosystem_bot_multi_hand_stability() {
    let mgr = make_manager(None);
    let tbl = mgr
        .create_table(&json!({"preset": "live_6max_autopilot", "dynamic_ecosystem": true, "step_mode": true}))
        .unwrap();
    let id = sid(&tbl);
    let mut tbl = mgr.update_options(&id, &json!({"hero_autopilot": true})).unwrap();
    assert_eq!(tbl["dynamic_ecosystem"], true);

    let mut seen: HashSet<String> = HashSet::new();
    for _ in 0..320 {
        tbl = mgr.step_simulation(&id, true, false).unwrap();
        let n = tbl["num_seats"].as_i64().unwrap();
        assert!((2..=9).contains(&n));
        let hs = tbl["hero_seat"].as_u64().unwrap() as usize;
        assert_eq!(tbl["seats"][hs]["player_id"], "Human_Hero");
        // Chips are conserved hand to hand except for rake and explicit rebuys: stacks never go negative.
        for s in tbl["seats"].as_array().unwrap() {
            assert!(s["stack_bb"].as_f64().unwrap() >= 0.0);
        }
        for ev in tbl["event_feed"].as_array().unwrap() {
            seen.insert(ev["kind"].as_str().unwrap().to_string());
        }
        if tbl["hand_number"].as_i64().unwrap() >= 10 {
            break;
        }
    }
    assert!(tbl["hand_number"].as_i64().unwrap() >= 10);
    let lifecycle = ["seat_join", "seat_leave", "seat_swap", "sit_out", "sit_in", "rebuy"];
    assert!(lifecycle.iter().any(|k| seen.contains(*k)), "expected ecosystem events, got {seen:?}");
}

#[test]
fn chip_conservation_with_rake_on_auto_tables() {
    // Every hand settles exactly: seat results sum to minus the rake.
    let db = Arc::new(MemoryStore::default());
    let mgr = make_manager(Some(db.clone()));
    let tbl = mgr
        .create_table(&json!({
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "ante": 0.1, "straddle": true,
            "seats": [
                {"player_id": "A", "controller": "ai_rta", "stack_bb": 300.0},
                {"player_id": "B", "controller": "bot_tag", "stack_bb": 300.0},
                {"player_id": "C", "controller": "bot_lag", "stack_bb": 300.0},
                {"player_id": "D", "controller": "bot_calling_station", "stack_bb": 300.0},
                {"player_id": "E", "controller": "bot_nit", "stack_bb": 300.0},
            ],
        }))
        .unwrap();
    let id = sid(&tbl);
    let mut t = tbl;
    for _ in 0..15 {
        assert_eq!(t["finished"], true, "all-bot table must play to completion");
        // Zero-sum per hand: sum of seat results == -rake (results rounded to 0.01 per seat).
        let net: f64 = t["seats"].as_array().unwrap().iter().map(|s| s["net_bb_last_hand"].as_f64().unwrap()).sum();
        let rake = t["rake_bb"].as_f64().unwrap();
        assert!((net + rake).abs() < 0.05, "hand {}: net {net} rake {rake}", t["hand_number"]);
        assert!(rake <= 3.0 + 1e-9);
        t = mgr.next_hand(&id, None).unwrap();
    }
    assert!(db.hands.lock().len() >= 15);
}
