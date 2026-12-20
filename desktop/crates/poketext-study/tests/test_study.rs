//! Pure-logic port of `tests/test_study.py` plus unit tests for `study::service_helpers`.

use poketext_core::schema::GameState;
use poketext_study::study::compare::{classify_hero_action, compare_with_strategy};
use poketext_study::study::replay::reconstruct_street_actions;
use poketext_study::study::service_helpers::{
    build_create_payload, evaluate_decision, review_record, spot_snapshot, street_is_postflop,
};
use serde_json::{json, Value};

fn seat(status: &str, bet: f64, stack: f64) -> Value {
    json!({"status": status, "street_bet_bb": bet, "stack_bb": stack})
}

fn seat100(status: &str, bet: f64) -> Value {
    seat(status, bet, 100.0)
}

fn acts(actions: &[Value]) -> Vec<(usize, String, f64)> {
    actions
        .iter()
        .map(|a| {
            (
                a["seat"].as_u64().unwrap() as usize,
                a["action"].as_str().unwrap().to_string(),
                a["amount_bb"].as_f64().unwrap(),
            )
        })
        .collect()
}

// ------------------------------------------------------------------------ TestReconstruction

#[test]
fn test_preflop_open_folds_to_hero() {
    let seats = vec![
        seat100("folded", 0.0),
        seat100("active", 2.5),
        seat100("folded", 0.0),
        seat100("active", 0.0), // hero BTN
        seat100("active", 0.5),
        seat100("active", 1.0),
    ];
    let out = reconstruct_street_actions(&seats, 3, 3, "preflop", 0.5, false).unwrap();
    assert_eq!(
        acts(&out),
        vec![
            (0, "fold".into(), 0.0),
            (1, "raise".into(), 2.5),
            (2, "fold".into(), 0.0),
        ]
    );
}

#[test]
fn test_hero_facing_three_bet_after_opening() {
    let seats = vec![
        seat100("folded", 0.0),
        seat100("folded", 0.0),
        seat100("active", 2.5), // hero CO opened
        seat100("active", 8.0), // BTN 3-bet
        seat100("folded", 0.5),
        seat100("folded", 1.0),
    ];
    let out = reconstruct_street_actions(&seats, 3, 2, "preflop", 0.5, false).unwrap();
    assert_eq!(
        acts(&out),
        vec![
            (0, "fold".into(), 0.0),
            (1, "fold".into(), 0.0),
            (2, "raise".into(), 2.5),
            (3, "raise".into(), 8.0),
            (4, "fold".into(), 0.0),
            (5, "fold".into(), 0.0),
        ]
    );
}

#[test]
fn test_flop_bet_raise_reraise_uses_intermediate_bet() {
    let out = reconstruct_street_actions(
        &[seat100("active", 9.0), seat100("active", 27.0)],
        0,
        0,
        "flop",
        0.5,
        false,
    )
    .unwrap();
    assert_eq!(
        acts(&out),
        vec![
            (1, "bet".into(), 3.0),
            (0, "raise".into(), 9.0),
            (1, "raise".into(), 27.0),
        ]
    );
}

#[test]
fn test_first_to_act_postflop_has_no_actions() {
    let out = reconstruct_street_actions(
        &[seat100("active", 0.0), seat100("active", 0.0)],
        0,
        1,
        "turn",
        0.5,
        false,
    )
    .unwrap();
    assert!(out.is_empty());
}

#[test]
fn test_straddle_moves_first_actor() {
    let seats = vec![
        seat100("active", 0.0), // BTN
        seat100("active", 0.5),
        seat100("active", 1.0),
        seat100("active", 2.0), // straddle
        seat100("active", 0.0),
    ];
    let out = reconstruct_street_actions(&seats, 0, 4, "preflop", 0.5, true).unwrap();
    assert!(out.is_empty());
}

#[test]
fn test_inconsistent_bets_raise() {
    let err = reconstruct_street_actions(
        &[
            seat100("active", 0.0),
            seat100("active", 5.0),
            seat100("active", 0.0),
        ],
        0,
        0,
        "flop",
        0.5,
        false,
    );
    assert!(err.is_err());
}

#[test]
fn test_hero_folded_raises() {
    let err = reconstruct_street_actions(
        &[seat100("folded", 0.0), seat100("active", 0.0)],
        0,
        0,
        "flop",
        0.5,
        false,
    );
    assert!(err.is_err());
}

// ------------------------------------------------------------------------ TestCompare

fn sample_strat() -> Value {
    json!({"check": 0.3, "bet_33p": 0.5, "bet_75p": 0.15, "all_in": 0.05})
}

#[test]
fn test_bet_sizes_map_to_nearest_key() {
    let strat = sample_strat();
    assert_eq!(
        classify_hero_action("bet", Some(3.0), &strat, 10.0, 0.0, 0.0, 0.0, 90.0).unwrap(),
        "bet_33p"
    );
    assert_eq!(
        classify_hero_action("bet", Some(8.0), &strat, 10.0, 0.0, 0.0, 0.0, 90.0).unwrap(),
        "bet_75p"
    );
    assert_eq!(
        classify_hero_action("bet", Some(90.0), &strat, 10.0, 0.0, 0.0, 0.0, 90.0).unwrap(),
        "all_in"
    );
    assert_eq!(
        classify_hero_action("all_in", None, &strat, 10.0, 0.0, 0.0, 0.0, 90.0).unwrap(),
        "all_in"
    );
}

#[test]
fn test_fold_without_bet_is_check_and_check_facing_bet_errors() {
    let strat = sample_strat();
    assert_eq!(
        classify_hero_action("fold", None, &strat, 10.0, 0.0, 0.0, 0.0, 90.0).unwrap(),
        "check"
    );
    assert!(classify_hero_action("check", None, &strat, 10.0, 3.0, 0.0, 3.0, 90.0).is_err());
}

#[test]
fn test_raise_uses_raise_keys_and_preflop_generic() {
    let strat = json!({"fold": 0.2, "call": 0.5, "raise_60p": 0.2, "raise_120p": 0.1});
    let key =
        classify_hero_action("raise", Some(15.0), &strat, 13.0, 3.0, 0.0, 3.0, 100.0).unwrap();
    assert_eq!(key, "raise_60p");

    let preflop_strat = json!({"raise": 0.6, "fold": 0.4});
    let key = classify_hero_action(
        "raise",
        Some(7.5),
        &preflop_strat,
        4.0,
        2.5,
        0.0,
        2.5,
        100.0,
    )
    .unwrap();
    assert_eq!(key, "raise");
}

#[test]
fn test_verdicts_and_ev_loss() {
    let strat = sample_strat();
    let evs = json!({"check": 2.0, "bet_33p": 3.0, "bet_75p": 2.5, "all_in": 1.0});
    assert_eq!(
        compare_with_strategy("bet_33p", &strat, Some(&evs), 1.0).unwrap()["verdict"],
        "principal"
    );
    assert_eq!(
        compare_with_strategy("check", &strat, Some(&evs), 1.0).unwrap()["verdict"],
        "mixta"
    );
    assert_eq!(
        compare_with_strategy("all_in", &strat, Some(&evs), 1.0).unwrap()["verdict"],
        "poco_frecuente"
    );
    let out = compare_with_strategy("fold", &strat, Some(&evs), 1.0).unwrap();
    assert_eq!(out["verdict"], "desvio");
    assert!(out["ev_loss_bb"].is_null());
    assert_eq!(
        compare_with_strategy("check", &strat, Some(&evs), 0.5).unwrap()["ev_loss_bb"],
        json!(2.0)
    );
}

// ------------------------------------------------------------------------ TestDeadMoneyInGameState

#[test]
fn test_pot_includes_dead_money_and_roundtrips() {
    let data = json!({
        "hand_id": "x",
        "street": "flop",
        "hero_seat": 0,
        "button_seat": 1,
        "hole_cards": ["As", "Ks"],
        "board": ["Ah", "7d", "2c"],
        "seats": [
            {"seat": 0, "player_id": "H", "stack": 97, "committed_street": 0, "committed_total": 0},
            {"seat": 1, "player_id": "V", "stack": 100, "committed_street": 3, "committed_total": 3},
        ],
        "dead_money": 10.0,
    });
    let st = GameState::from_value(&data).unwrap();
    assert_eq!(st.pot(), 13.0);
    assert_eq!(GameState::from_value(&st.to_value()).unwrap().dead_money, 10.0);
}

// ------------------------------------------------------------------------ service_helpers tests

#[test]
fn test_build_create_payload_and_street_is_postflop() {
    let draft = json!({
        "small_blind": 0.25,
        "big_blind": 0.5,
        "button_seat": 0,
        "hero_seat": 0,
        "street": "flop",
        "initial_board": "Ah7d2c",
        "initial_pot_bb": 9.0,
        "rake_pct": 0.0,
        "seats": [
            {"player_id": "HeroNick", "stack_bb": 97, "hole_cards": "AsTh"},
            {"player_id": "", "stack_bb": 0},
        ],
    });
    assert!(street_is_postflop(&draft));
    assert!(!street_is_postflop(&json!({})));
    assert!(!street_is_postflop(&json!({"street": "preflop"})));

    let payload = build_create_payload(&draft, "study_abc123").unwrap();
    assert_eq!(payload["session_id"], "study_abc123");
    assert_eq!(payload["name"], "Estudio");
    assert_eq!(payload["small_blind"], 0.25);
    assert_eq!(payload["big_blind"], 0.5);
    assert_eq!(payload["rake_pct"], 0.0);
    assert_eq!(payload["rake_cap_bb"], 3.0);
    assert_eq!(payload["initial_board"], json!(["Ah", "7d", "2c"]));
    assert_eq!(payload["initial_pot_bb"], 9.0);
    assert_eq!(payload["seats"][0]["controller"], "human");
    assert_eq!(payload["seats"][0]["hole_cards"], json!(["As", "Th"]));
    assert_eq!(payload["seats"][1]["player_id"], "Jugador_2");
    assert_eq!(payload["seats"][1]["stack_bb"], 100.0);
    assert_eq!(payload["seats"][1]["controller"], "manual");

    let missing_cards = json!({
        "hero_seat": 0,
        "seats": [{"player_id": "Hero", "stack_bb": 100}],
    });
    let err = build_create_payload(&missing_cards, "study_1").unwrap_err();
    assert_eq!(err.status, 400);
}

#[test]
fn test_spot_snapshot_evaluate_decision_and_review_record() {
    let sess = json!({
        "hero_seat": 0,
        "street": "flop",
        "big_blind": 0.5,
        "board": ["Ah", "7d", "2c"],
        "pot_bb": 15.0,
        "to_call_bb": 6.0,
        "current_bet_bb": 6.0,
        "legal_actions": [{"action": "fold"}, {"action": "call"}],
        "seats": [
            {
                "seat": 0,
                "player_id": "HeroNick",
                "position": "BTN",
                "cards": ["As", "Th"],
                "stack_bb": 97.0,
                "committed_street_bb": 0.0,
                "in_hand": true
            },
            {
                "seat": 1,
                "player_id": "Villa4",
                "position": "BB",
                "stack_bb": 120.0,
                "committed_street_bb": 6.0,
                "in_hand": true
            }
        ],
        "advisor": {
            "strategy": {"fold": 0.1, "call": 0.7, "raise_75p": 0.2},
            "action_evs": {"fold": 0.0, "call": 2.5, "raise_75p": 2.0}
        }
    });

    let snap = spot_snapshot(&sess).unwrap();
    assert_eq!(snap["effective_stack_bb"], 97.0);
    assert_eq!(snap["players_in_hand"], 2);
    assert_eq!(snap["hero_max_commit_bb"], 97.0);

    let hero_act = json!({"action": "call"});
    let (spot, advisor, cmp) = evaluate_decision(&sess, &hero_act).unwrap();
    assert_eq!(cmp["hero_key"], "call");
    assert_eq!(cmp["verdict"], "principal");
    assert_eq!(cmp["ev_loss_bb"], 0.0);

    let rec = review_record(
        "screenshot",
        "ref_1",
        &spot,
        &advisor,
        &cmp,
        &hero_act,
        "test note",
    );
    assert_eq!(rec["hero_cards"], "AsTh");
    assert_eq!(rec["board"], "Ah7d2c");
    assert_eq!(rec["hero_action"], "call");
    assert!(rec["hero_amount_bb"].is_null());
    assert_eq!(rec["notes"], "test note");
    assert_eq!(rec["verdict"], "principal");

    // Check facing a bet must return StudyError(400)
    let bad = evaluate_decision(&sess, &json!({"action": "check"})).unwrap_err();
    assert_eq!(bad.status, 400);

    // Missing advisor must return StudyError(422)
    let mut no_adv = sess.clone();
    no_adv.as_object_mut().unwrap().remove("advisor");
    let err422 = evaluate_decision(&no_adv, &hero_act).unwrap_err();
    assert_eq!(err422.status, 422);
}
