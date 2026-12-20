//! Port of `tests/test_history_importer.py` (replay through the Custom Table engine, stub RTA).

mod common;

use common::*;
use serde_json::{json, Value};

fn import(env: &Env, text: &str, extra: Value) -> Value {
    let mut payload = json!({"text": text});
    if let Value::Object(m) = extra {
        for (k, v) in m {
            payload[k] = v;
        }
    }
    poketext_study::history::importer::import_hand_histories(&env.svc, &payload).unwrap()
}

#[test]
fn pokerstars_showdown_hand_is_replayed_and_deduplicated() {
    let env = Env::new();
    let out = import(&env, PS_SHOWDOWN, json!({}));
    assert_eq!(out["total_hands"], 1, "{out}");
    assert_eq!(out["imported"], 1, "{}", out["results"]);
    assert_eq!(out["heroes"], json!(["Hero"]));
    assert_eq!(out["sites"], json!(["pokerstars"]));
    assert!(env.db.hand_exists("PS-254123456789").unwrap());
    // The hero won a showdown: net result must be positive in bb.
    assert!(out["results"][0]["hero_net_bb"].as_f64().unwrap() > 0.0, "{out}");
    // No study table is left behind.
    assert_eq!(env.svc.manager.list_sessions(), json!([]));

    let again = import(&env, PS_SHOWDOWN, json!({}));
    assert_eq!(again["duplicates"], 1);
    assert_eq!(again["imported"], 0);
}

#[test]
fn gg_ante_and_utg_straddle() {
    let env = Env::new();
    let out = import(&env, GG_ANTE_STRADDLE, json!({}));
    assert_eq!(out["imported"], 1, "{}", out["results"]);
    assert!(env.db.hand_exists("GG-RC1234567890").unwrap());
}

#[test]
fn gg_all_in_showdown() {
    let env = Env::new();
    let out = import(&env, GG_SHOWDOWN, json!({}));
    assert_eq!(out["imported"], 1, "{}", out["results"]);
}

#[test]
fn review_hero_decisions_fills_the_journal() {
    let env = Env::new();
    let out = import(&env, PS_SHOWDOWN, json!({"review_hero_decisions": true}));
    assert_eq!(out["imported"], 1, "{}", out["results"]);
    // Hero acts 5 times: preflop call x2, flop bet, turn bet, river bet.
    assert_eq!(out["reviews_created"], 5, "{}", out["results"]);
    let reviews = env.db.list_study_reviews(50, Some("hand_history")).unwrap();
    let reviews = reviews.as_array().unwrap();
    assert_eq!(reviews.len(), 5);
    let mut refs: Vec<&str> = reviews.iter().map(|r| r["source_ref"].as_str().unwrap()).collect();
    refs.sort_unstable();
    assert_eq!(refs[0], "PS-254123456789#1");
    let mut streets: Vec<&str> = reviews.iter().map(|r| r["street"].as_str().unwrap()).collect();
    streets.sort_unstable();
    assert_eq!(streets, ["flop", "preflop", "preflop", "river", "turn"]);
    let first = reviews
        .iter()
        .find(|r| r["source_ref"].as_str().unwrap().ends_with("#1"))
        .unwrap();
    assert_eq!(first["hero_cards"], "AhKd");
    assert_eq!(first["hero_key"], "call");
    // The stub (not a real engine) answered every decision.
    assert_eq!(first["advisor"]["engine_tier"], STUB_TIER);

    // Re-importing the same hand is a duplicate and creates no extra reviews.
    let again = import(&env, PS_SHOWDOWN, json!({"review_hero_decisions": true}));
    assert_eq!(again["reviews_created"], 0);
    assert_eq!(env.db.list_study_reviews(50, Some("hand_history")).unwrap().as_array().unwrap().len(), 5);
}

#[test]
fn unsupported_hands_are_reported_not_imported() {
    let env = Env::new();
    let text = [PS_TOURNAMENT, PS_DEAD_BLIND, PS_SHOWDOWN].join("\n\n\n");
    let out = import(&env, &text, json!({}));
    assert_eq!(out["total_hands"], 2);
    assert_eq!(out["parse_errors"].as_array().unwrap().len(), 1); // tournament
    assert_eq!(out["imported"], 1);
    assert_eq!(out["failed"], 1);
    let failed = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["status"] == "failed")
        .unwrap();
    assert!(failed["error"].as_str().unwrap().contains("ciegas muertas"), "{failed}");
    assert!(!env.db.hand_exists(failed["hand_id"].as_str().unwrap()).unwrap());
}

#[test]
fn chunking_with_offset() {
    let env = Env::new();
    let text = [PS_SHOWDOWN, GG_ANTE_STRADDLE, GG_SHOWDOWN].join("\n\n\n");
    let first = import(&env, &text, json!({"limit": 2}));
    assert_eq!(first["total_hands"], 3);
    assert_eq!(first["next_offset"], 2);
    let second = import(&env, &text, json!({"offset": 2, "limit": 2}));
    assert_eq!(second["next_offset"], Value::Null);
    assert_eq!(second["parse_errors"], json!([]));
    assert_eq!(first["imported"].as_i64().unwrap() + second["imported"].as_i64().unwrap(), 3);
}

#[test]
fn import_endpoint_with_reviews_feeds_the_journal() {
    // Port of TestHistoryImportApi: /v1/history/import then /v1/study/reviews?source=hand_history.
    let env = Env::new();
    let out = env
        .svc
        .handle_post("/v1/history/import", &json!({"text": GG_SHOWDOWN, "review_hero_decisions": true}))
        .unwrap();
    assert_eq!(out["imported"], 1, "{out}");
    assert!(out["reviews_created"].as_i64().unwrap() >= 2);
    let journal = env.svc.list_reviews_query(None, Some("hand_history")).unwrap();
    assert_eq!(journal["summary"]["total"], out["reviews_created"]);
}

#[test]
fn empty_text_is_a_400_and_options_are_clamped() {
    let env = Env::new();
    let e = poketext_study::history::importer::import_hand_histories(&env.svc, &json!({"text": "  \n"})).unwrap_err();
    assert_eq!((e.status, e.message.as_str()), (400, "El archivo está vacío."));
    let out = import(&env, PS_SHOWDOWN, json!({"limit": 9999, "offset": -4, "rake_pct": 5}));
    assert_eq!(out["offset"], 0);
    assert_eq!(out["imported"], 1);
}
