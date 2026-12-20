//! Port of the evaluation/match parts of tests/test_dcfr_and_evaluation.py, plus coverage of the
//! baselines and the HU interactive table (table_session.py) with a stub Decider.

mod common;

use std::sync::Arc;

use common::{MemoryStore, StubDecider};
use poketext_core::cards::{card_from_str, seeded_rng};
use poketext_core::schema::{ActionType, GameState, LegalAction, SeatState, Street};
use poketext_core::{Decider, HandStore};
use poketext_tables::baselines::{make_opponent, HeuristicBaseline, PokerAgent, RandomLegalBaseline, RouterAgent};
use poketext_tables::match_runner::{exact_or_mc_hu_equity, run_duplicate_match, MatchConfig};
use poketext_tables::{InteractiveTableManager, StartHandOptions};
use serde_json::json;

#[test]
fn duplicate_match_and_aivat_variance_reduction() {
    let router: Arc<dyn Decider> = Arc::new(StubDecider::new(77));
    let mut hero = RouterAgent::new(router, "HybridTest");
    let mut villain = HeuristicBaseline::calling_station(88, 60);
    let cfg = MatchConfig { num_deals: 40, duplicate: true, starting_stack_bb: 100.0, seed: 555, aivat_mc_samples: 100, ..Default::default() };
    let (summary, outcomes) = run_duplicate_match(&mut hero, &mut villain, &cfg, None).unwrap();
    assert_eq!(summary.hands, 80);
    assert_eq!(summary.duplicate_pairs, 40);
    assert!(summary.duplicate_paired.is_some());
    assert!(!outcomes.is_empty());
    assert!(summary.variance_reduction_aivat_vs_raw > 1.05, "{}", summary.variance_reduction_aivat_vs_raw);
    assert_eq!(summary.hero_name, "HybridTest");
    assert_eq!(summary.villain_name, "CallingStation_Baseline");
    let v = summary.to_value();
    for k in ["raw", "all_in_ev", "duplicate_paired", "aivat", "aivat_duplicate_paired", "tier_usage", "ev_by_final_street"] {
        assert!(v.get(k).is_some(), "missing {k}");
    }
    assert!(v["tier_usage"].as_object().unwrap().keys().all(|k| k.starts_with("stub_")));

    // Zero-sum mirror: each deal's two hands share cards; outcome fields are coherent.
    for o in &outcomes {
        assert!(["preflop", "flop", "turn", "river"].contains(&o.final_street.as_str()));
        assert!(o.hero_net_bb.abs() <= 100.0 + 1e-9);
    }

    // Self-play symmetry: the AIVAT duplicate CI should cover 0 bb/100 comfortably.
    let mut p1 = HeuristicBaseline::calling_station(10, 50);
    let mut p2 = HeuristicBaseline::calling_station(20, 50);
    let cfg2 = MatchConfig { num_deals: 35, duplicate: true, seed: 999, aivat_mc_samples: 80, ..Default::default() };
    let (self_sum, _) = run_duplicate_match(&mut p1, &mut p2, &cfg2, None).unwrap();
    let adp = self_sum.aivat_duplicate_paired.unwrap();
    assert!(adp.ci95_low <= 15.0, "{adp:?}");
    assert!(adp.ci95_high >= -15.0, "{adp:?}");
}

#[test]
fn match_persists_hands_and_writes_jsonl() {
    let store = Arc::new(MemoryStore::default());
    let dir = std::env::temp_dir().join(format!("poketext_tables_test_{}", std::process::id()));
    let log = dir.join("sub").join("match.jsonl");
    let cfg = MatchConfig {
        num_deals: 6,
        rake_pct: 0.05,
        rake_cap_bb: 3.0,
        aivat_mc_samples: 40,
        log_jsonl_path: Some(log.clone()),
        table_id: "bench_test".into(),
        ..Default::default()
    };
    let mut hero = make_opponent("tag", 1).unwrap();
    let mut villain = make_opponent("lag", 2).unwrap();
    let db: Arc<dyn HandStore> = store.clone();
    let (summary, outcomes) = run_duplicate_match(&mut *hero, &mut *villain, &cfg, Some(db)).unwrap();
    assert_eq!(summary.hands, 12);
    let hands = store.hands.lock();
    assert_eq!(hands.len(), 12);
    assert!(hands.iter().all(|h| h.hand_id.starts_with("bench_test_d") && h.table_id == "bench_test"));
    assert!(hands.iter().all(|h| h.rake_bb <= 3.0 + 1e-9));
    for (h, o) in hands.iter().zip(outcomes.iter()) {
        assert!((h.hero_net_bb - o.hero_net_bb).abs() < 1e-9);
        assert!((h.aivat_net_bb - o.aivat_net_bb()).abs() < 1e-9);
        assert_eq!(h.board.len(), Street::parse(&h.final_street).unwrap().expected_board_len());
        if h.went_to_showdown {
            assert_eq!(h.showdowns.as_ref().unwrap().len(), 2);
        }
    }
    assert_eq!(store.tables.lock()[0].table_id, "bench_test");
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.lines().count(), 12);
    let first: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(first["hand_id"], "d0_a");
    let _ = std::fs::remove_dir_all(dir);
    assert!(make_opponent("bogus", 1).is_err());
}

#[test]
fn hu_equity_exact_and_mc() {
    let h = |a: &str, b: &str| (card_from_str(a).unwrap(), card_from_str(b).unwrap());
    let board: Vec<u8> = ["2c", "7d", "9h", "Jc"].iter().map(|c| card_from_str(c).unwrap()).collect();
    let mut rng = seeded_rng(1);
    let aa = h("As", "Ah");
    let kk = h("Ks", "Kh");
    // Turn: exact over the 44 unseen rivers; KK needs one of the 2 remaining kings.
    let eq = exact_or_mc_hu_equity(aa, kk, &board, 10, &mut rng);
    assert!((eq - 42.0 / 44.0).abs() < 1e-12, "{eq}");
    let pre = exact_or_mc_hu_equity(aa, kk, &[], 3000, &mut rng);
    assert!((0.77..0.86).contains(&pre), "{pre}");
    let flop_exact = exact_or_mc_hu_equity(aa, kk, &board[..3], 990, &mut rng);
    assert!((0.85..0.95).contains(&flop_exact), "{flop_exact}");
}

fn state_for(hole: [&str; 2], legal: Vec<LegalAction>, street: Street, board: Vec<&str>) -> GameState {
    let mut seats = vec![SeatState::new(0, "h", 99.0), SeatState::new(1, "v", 97.0)];
    seats[0].committed_street = 1.0;
    seats[0].committed_total = 1.0;
    seats[1].committed_street = 3.0;
    seats[1].committed_total = 3.0;
    let mut st = GameState::new("x", street, 0, 1, [hole[0].into(), hole[1].into()], board.into_iter().map(String::from).collect(), seats);
    st.legal_actions = legal;
    st
}

#[test]
fn baselines_pick_legal_actions() {
    let legal = vec![
        LegalAction::new(ActionType::Fold, 0.0, 0.0),
        LegalAction::new(ActionType::Call, 3.0, 3.0),
        LegalAction::new(ActionType::Raise, 5.0, 100.0),
    ];
    let st = state_for(["As", "Ah"], legal.clone(), Street::Preflop, vec![]);
    let mut tag = HeuristicBaseline::tight_aggressive(101, 50);
    let d = tag.act(&st).unwrap();
    assert_eq!(d.recommended_action, ActionType::Raise);
    assert!(d.amount >= 5.0 && d.amount <= 100.0);
    assert_eq!(d.engine_tier, "baseline_TAG_Baseline");

    let trash = state_for(["7c", "2d"], legal.clone(), Street::Preflop, vec![]);
    let mut nit = HeuristicBaseline::nit(355, 50);
    let folds = (0..20).filter(|_| nit.act(&trash).unwrap().recommended_action == ActionType::Fold).count();
    assert!(folds >= 18, "{folds}");

    let mut rnd = RandomLegalBaseline::new(404);
    for _ in 0..30 {
        let d = rnd.act(&st).unwrap();
        let la = legal.iter().find(|l| l.action == d.recommended_action).unwrap();
        assert!(d.amount >= la.min_amount - 1e-9 && d.amount <= la.max_amount + 1e-9);
    }
    let mut tilt = make_opponent("tilt_drift", 5).unwrap();
    assert_eq!(tilt.name(), "NonStationary_Tilt_Baseline");
    let post = state_for(["As", "Kh"], legal, Street::Flop, vec!["Ad", "7c", "2h"]);
    assert!(tilt.act(&post).is_ok());
}

#[test]
fn hu_interactive_table_plays_to_completion_and_persists() {
    let ai: Arc<dyn Decider> = Arc::new(StubDecider::new(5));
    let store = Arc::new(MemoryStore::default());
    let db: Arc<dyn HandStore> = store.clone();
    let mgr = InteractiveTableManager::new(ai, None, Some(db), 2026);
    let mut finished_hands = 0;
    let mut sid: Option<String> = None;
    for hand in 0..6 {
        let opts = StartHandOptions { session_id: sid.clone(), ..Default::default() };
        let mut s = mgr.start_hand(opts).unwrap();
        sid = Some(s["session_id"].as_str().unwrap().to_string());
        assert_eq!(s["hand_number"], hand + 1);
        assert_eq!(s["human_position"], if hand % 2 == 0 { "BTN/SB" } else { "BB" });
        let mut guard = 0;
        while s["finished"] == false && guard < 40 {
            guard += 1;
            assert!(s["advisor"]["engine_tier"].as_str().unwrap().starts_with("stub_"));
            let legal: Vec<String> = s["legal_actions"].as_array().unwrap().iter().map(|l| l["action"].as_str().unwrap().to_string()).collect();
            let act = if legal.contains(&"check".to_string()) { "check" } else { "call" };
            s = mgr.apply_human_action(sid.as_deref().unwrap(), act, 0.0, None).unwrap();
        }
        assert_eq!(s["finished"], true);
        assert!(s["advisor"].is_null());
        assert!(!s["winner_summary"].as_str().unwrap().is_empty());
        if s["ai_cards"] != json!(["??", "??"]) {
            assert_eq!(s["board"].as_array().unwrap().len(), 5);
        }
        finished_hands += 1;
    }
    assert_eq!(finished_hands, 6);
    let hands = store.hands.lock();
    assert_eq!(hands.len(), 6);
    assert!(hands.iter().all(|h| h.hero_id == "Poketext_RTA" && h.villain_id == "Human_Pro"));
    // Zero-sum before rake: hero_net (AI) + human net = -rake.
    assert!(mgr.apply_human_action("missing", "fold", 0.0, None).unwrap_err().http_status() == 404);
    let p = StartHandOptions::from_payload(&json!({"human_id": "Me", "rake_pct": 0.0, "advisor_enabled": false})).unwrap();
    let s = mgr.start_hand(p).unwrap();
    assert_eq!(s["human_id"], "Me");
    assert_eq!(s["advisor_enabled"], false);
    assert!(s["advisor"].is_null());
}
