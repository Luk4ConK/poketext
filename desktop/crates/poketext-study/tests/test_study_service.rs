//! Service/API half of `tests/test_study.py` (`TestStudyApi`) with a deterministic stub RTA.

mod common;

use std::sync::Arc;

use common::{Env, StubDecider, STUB_TIER};
use poketext_study::study::service::StudyService;
use serde_json::{json, Value};

fn flop_draft() -> Value {
    json!({
        "small_blind": 0.25,
        "big_blind": 0.5,
        "button_seat": 0,
        "hero_seat": 0,
        "street": "flop",
        "initial_board": "Ah7d2c",
        "initial_pot_bb": 9.0,
        "seats": [
            {"player_id": "HeroNick", "stack_bb": 97, "hole_cards": "AsTh", "status": "active", "street_bet_bb": 0},
            {"player_id": "Villa4", "stack_bb": 126, "status": "active", "street_bet_bb": 6},
        ],
    })
}

#[test]
fn review_endpoint_records_journal_entry() {
    let env = Env::new();
    let svc = &env.svc;
    let res = svc
        .handle_post(
            "/v1/study/review",
            &json!({"draft": flop_draft(), "hero_action": {"action": "call"}, "notes": "test"}),
        )
        .unwrap();
    assert_eq!(res["replayed_actions"], json!([{"seat": 1, "action": "bet", "amount_bb": 6.0}]));
    assert_eq!(res["spot"]["pot_bb"], json!(15.0));
    assert_eq!(res["spot"]["to_call_bb"], json!(6.0));
    assert_eq!(res["comparison"]["hero_key"], "call");
    // The stub strategy is call 0.6 / raise_60p 0.3 / fold 0.1 -> calling is the main line.
    assert_eq!(res["comparison"]["verdict"], "principal");
    assert_eq!(res["advisor"]["engine_tier"], STUB_TIER);
    assert_eq!(res["warnings"], json!([]));
    assert_eq!(res["hero_action"], json!({"action": "call"}));
    assert!(res["id"].as_i64().unwrap() > 0);

    let journal = svc.list_reviews_query(None, None).unwrap();
    assert_eq!(journal["summary"]["total"], 1);
    let entry = &journal["reviews"][0];
    assert_eq!(entry["hero_cards"], "AsTh");
    assert_eq!(entry["notes"], "test");
    assert_eq!(entry["source"], "screenshot");
    assert!(entry["source_ref"].as_str().unwrap().starts_with("study_"));

    // A study replay never leaves a table behind in the live Custom tab.
    assert_eq!(svc.manager.list_sessions(), json!([]));

    // Checking while facing a bet is rejected with 400.
    let err = svc
        .handle_post("/v1/study/review", &json!({"draft": flop_draft(), "hero_action": {"action": "check"}}))
        .unwrap_err();
    assert_eq!(err.status, 400);
    assert_eq!(svc.manager.list_sessions(), json!([]));

    let id = entry["id"].as_i64().unwrap();
    let del = svc.handle_post("/v1/study/reviews/delete", &json!({"id": id})).unwrap();
    assert_eq!(del, json!({"deleted": true}));
    assert_eq!(svc.list_reviews_query(None, None).unwrap()["summary"]["total"], 0);
    let del2 = svc.handle_post("/v1/study/reviews/delete", &json!({"id": id})).unwrap();
    assert_eq!(del2, json!({"deleted": false}));
}

#[test]
fn raise_is_classified_against_the_stub_sized_keys() {
    let env = Env::new();
    let res = env
        .svc
        .review_spot(&flop_draft(), &json!({"action": "raise", "amount_bb": 20.0}), "screenshot", "ref-1", "")
        .unwrap();
    assert_eq!(res["comparison"]["hero_key"], "raise_60p");
    assert_eq!(res["comparison"]["verdict"], "mixta");
    assert_eq!(res["comparison"]["ev_loss_bb"], json!(0.0));
    let rows = env.svc.list_reviews(10, Some("screenshot")).unwrap();
    assert_eq!(rows["reviews"][0]["source_ref"], "ref-1");
    assert_eq!(env.svc.list_reviews(10, Some("hand_history")).unwrap()["reviews"], json!([]));
}

#[test]
fn warning_is_emitted_exactly_when_reconstructed_call_differs_from_loaded_bets() {
    let env = Env::new();
    // Hero only has 3bb behind but villa bet 6: the loaded bets say "call 3", the engine decides.
    let mut draft = flop_draft();
    draft["seats"][0]["stack_bb"] = json!(3.0);
    let res = env.svc.review_spot(&draft, &json!({"action": "call"}), "screenshot", "", "").unwrap();
    let to_call = res["spot"]["to_call_bb"].as_f64().unwrap();
    let warnings = res["warnings"].as_array().unwrap();
    assert_eq!(!warnings.is_empty(), (to_call - 3.0).abs() > 0.05, "{res}");
    for w in warnings {
        assert!(w.as_str().unwrap().contains("difiere de las apuestas cargadas"));
    }
}

#[test]
fn route_validation_and_status_codes() {
    let env = Env::new();
    let svc = &env.svc;
    let e = svc.handle_post("/v1/study/review", &json!({"draft": {}})).unwrap_err();
    assert_eq!((e.status, e.message.as_str()), (400, "Faltan 'draft' y 'hero_action'."));
    let e = svc.handle_post("/v1/study/reviews/delete", &json!({})).unwrap_err();
    assert_eq!(e.status, 400);
    let e = svc.handle_post("/v1/study/nope", &json!({})).unwrap_err();
    assert_eq!(e.status, 404);
    assert!(e.message.contains("Unknown route"));
    let e = svc.list_reviews_query(Some("abc"), None).unwrap_err();
    assert_eq!(e.status, 400);
    // Missing Hero cards -> 400 with the Spanish message.
    let mut draft = flop_draft();
    draft["seats"][0].as_object_mut().unwrap().remove("hole_cards");
    let e = svc
        .handle_post("/v1/study/review", &json!({"draft": draft, "hero_action": {"action": "call"}}))
        .unwrap_err();
    assert_eq!(e.status, 400);
    assert!(e.message.contains("Faltan las 2 cartas del Hero"));
    // Limit is clamped like api.py.
    assert!(svc.list_reviews_query(Some("100000"), None).is_ok());
    assert!(svc.list_reviews_query(Some("-5"), None).is_ok());
}

#[test]
fn board_street_mismatch_and_wrong_actor_are_study_errors() {
    let env = Env::new();
    let mut draft = flop_draft();
    draft["street"] = json!("turn");
    let e = env
        .svc
        .review_spot(&draft, &json!({"action": "call"}), "screenshot", "", "")
        .unwrap_err();
    assert_eq!(e.status, 400);
    assert!(e.message.contains("flop") && e.message.contains("turn"), "{}", e.message);
    assert_eq!(env.svc.manager.list_sessions(), json!([]));
}

#[test]
fn without_a_database_everything_answers_503() {
    let svc = StudyService::with_decider(Arc::new(StubDecider), None, None, None);
    let e = svc
        .review_spot(&flop_draft(), &json!({"action": "call"}), "screenshot", "", "")
        .unwrap_err();
    assert_eq!(e.status, 503);
    assert_eq!(svc.list_reviews(10, None).unwrap_err().status, 503);
    assert_eq!(svc.delete_review(1).unwrap_err().status, 503);
    let e = svc.handle_post("/v1/history/import", &json!({"text": "x"})).unwrap_err();
    assert_eq!(e.status, 503);
}
