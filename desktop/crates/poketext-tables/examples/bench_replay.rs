//! Micro-benchmark for CustomTableManager replay lifecycle (simulating StudyService::replay_to_decision
//! and bulk hand-history import) plus HU duplicate match mc=120 (AIVAT) throughput.
//!
//! Usage: `bench_replay [iters] [hu_deals] [reps]`

use std::sync::Arc;
use std::time::Instant;

use poketext_core::schema::{ActionType, DecisionResponse, GameState};
use poketext_core::{Decider, PoketextError};
use poketext_tables::{
    run_duplicate_match, CustomTableManager, HeuristicBaseline, MatchConfig, RandomLegalBaseline,
};
use serde_json::{json, Map};

struct FastStubDecider;
impl Decider for FastStubDecider {
    fn decide(&self, s: &GameState) -> Result<DecisionResponse, PoketextError> {
        let act = if s.legal_actions.iter().any(|l| l.action == ActionType::Check) {
            ActionType::Check
        } else {
            ActionType::Call
        };
        Ok(DecisionResponse {
            hand_id: s.hand_id.clone(),
            recommended_action: act,
            amount: 0.0,
            strategy: vec![(act.as_str().into(), 1.0)],
            action_evs: vec![],
            engine_tier: "stub".into(),
            exploitability_pct_pot: None,
            iterations: 0,
            latency_ms: 0.0,
            metadata: Map::new(),
        })
    }
}

fn bench_replay_6max_preflop(iters: usize) -> Result<f64, PoketextError> {
    let mgr = CustomTableManager::new(Arc::new(FastStubDecider), None, None, None, 4242);
    let start = Instant::now();
    for i in 0..iters {
        let sid = format!("study_pre_{i}");
        let payload = json!({
            "session_id": sid,
            "name": "Study Replay Preflop",
            "small_blind": 0.5,
            "big_blind": 1.0,
            "ante": 0.0,
            "straddle": false,
            "rake_pct": 0.05,
            "rake_cap_bb": 3.0,
            "deck_mode": "manual",
            "step_mode": false,
            "dynamic_ecosystem": false,
            "advisor_enabled": false,
            "auto_top_up": false,
            "button_seat": 0,
            "hero_seat": 0,
            "seats": [
                {"player_id": "Hero", "controller": "human", "stack_bb": 100.0, "is_hero": true, "hole_cards": ["As", "Ks"]},
                {"player_id": "SB", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "BB", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "UTG", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "HJ", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "CO", "controller": "manual", "stack_bb": 100.0},
            ],
        });
        let _ = mgr.create_table(&payload)?;
        mgr.apply_action(&sid, "raise", 2.5, None, Some(0.0), Some(3))?;
        mgr.apply_action(&sid, "fold", 0.0, None, Some(0.0), Some(4))?;
        let s = mgr.apply_action(&sid, "call", 2.5, None, Some(0.0), Some(5))?;
        assert_eq!(s["actor_seat"], 0);
        mgr.remove_session(&sid);
    }
    Ok(start.elapsed().as_secs_f64() * 1e6 / iters as f64)
}

fn bench_hh_import_6max_full_hand(iters: usize) -> Result<f64, PoketextError> {
    let mgr = CustomTableManager::new(Arc::new(FastStubDecider), None, None, None, 4242);
    let start = Instant::now();
    for i in 0..iters {
        let sid = format!("hh_{i}");
        let payload = json!({
            "session_id": sid,
            "name": "HH 6-Max",
            "small_blind": 0.5,
            "big_blind": 1.0,
            "ante": 0.0,
            "straddle": false,
            "rake_pct": 0.05,
            "rake_cap_bb": 3.0,
            "deck_mode": "manual",
            "step_mode": false,
            "dynamic_ecosystem": false,
            "advisor_enabled": false,
            "auto_top_up": false,
            "button_seat": 0,
            "hero_seat": 0,
            "seats": [
                {"player_id": "Hero", "controller": "human", "stack_bb": 100.0, "is_hero": true, "hole_cards": ["As", "Ks"]},
                {"player_id": "P1", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "P2", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "P3", "controller": "manual", "stack_bb": 100.0, "hole_cards": ["Qh", "Qd"]},
                {"player_id": "P4", "controller": "manual", "stack_bb": 100.0},
                {"player_id": "P5", "controller": "manual", "stack_bb": 100.0},
            ],
        });
        let _ = mgr.create_table(&payload)?;
        // Preflop: UTG raise 3, HJ fold, CO fold, BTN call, SB fold, BB fold
        mgr.apply_action(&sid, "raise", 3.0, None, Some(0.0), Some(3))?;
        mgr.apply_action(&sid, "fold", 0.0, None, Some(0.0), Some(4))?;
        mgr.apply_action(&sid, "fold", 0.0, None, Some(0.0), Some(5))?;
        mgr.apply_action(&sid, "call", 3.0, None, Some(0.0), Some(0))?;
        mgr.apply_action(&sid, "fold", 0.0, None, Some(0.0), Some(1))?;
        mgr.apply_action(&sid, "fold", 0.0, None, Some(0.0), Some(2))?;
        // Flop
        mgr.set_cards(&sid, &json!({"target": "flop", "cards": ["Ah", "7d", "2c"]}))?;
        mgr.apply_action(&sid, "bet", 4.0, None, Some(0.0), Some(3))?;
        mgr.apply_action(&sid, "call", 4.0, None, Some(0.0), Some(0))?;
        // Turn
        mgr.set_cards(&sid, &json!({"target": "turn", "cards": ["9s"]}))?;
        mgr.apply_action(&sid, "check", 0.0, None, Some(0.0), Some(3))?;
        mgr.apply_action(&sid, "bet", 8.0, None, Some(0.0), Some(0))?;
        mgr.apply_action(&sid, "call", 8.0, None, Some(0.0), Some(3))?;
        // River
        mgr.set_cards(&sid, &json!({"target": "river", "cards": ["3d"]}))?;
        mgr.apply_action(&sid, "check", 0.0, None, Some(0.0), Some(3))?;
        let s = mgr.apply_action(&sid, "check", 0.0, None, Some(0.0), Some(0))?;
        assert_eq!(s["finished"], true);
        mgr.remove_session(&sid);
    }
    Ok(start.elapsed().as_secs_f64() * 1e6 / iters as f64)
}

fn bench_hu_mc120_random(seed: u64, deals: usize) -> Result<f64, PoketextError> {
    let mut hero = RandomLegalBaseline::new(seed ^ 0xD00D);
    let mut villain = RandomLegalBaseline::new(seed ^ 0xBEEF);
    let cfg = MatchConfig {
        num_deals: deals,
        duplicate: true,
        seed,
        rake_pct: 0.05,
        rake_cap_bb: 3.0,
        aivat_mc_samples: 120,
        ..MatchConfig::default()
    };
    let start = Instant::now();
    let (_, outcomes) = run_duplicate_match(&mut hero, &mut villain, &cfg, None)?;
    Ok(outcomes.len() as f64 / start.elapsed().as_secs_f64())
}

fn bench_hu_mc120_tag_vs_lag(seed: u64, deals: usize) -> Result<f64, PoketextError> {
    let mut hero = HeuristicBaseline::tight_aggressive(seed ^ 0x101, 120);
    let mut villain = HeuristicBaseline::loose_aggressive(seed ^ 0x202, 120);
    let cfg = MatchConfig {
        num_deals: deals,
        duplicate: true,
        seed,
        rake_pct: 0.05,
        rake_cap_bb: 3.0,
        aivat_mc_samples: 120,
        ..MatchConfig::default()
    };
    let start = Instant::now();
    let (_, outcomes) = run_duplicate_match(&mut hero, &mut villain, &cfg, None)?;
    Ok(outcomes.len() as f64 / start.elapsed().as_secs_f64())
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> Result<(), PoketextError> {
    let arg = |i: usize, d: usize| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let iters = arg(1, 2000);
    let hu_deals = arg(2, 1000);
    let reps = arg(3, 3);

    let mut r_pre = Vec::with_capacity(reps);
    let mut r_hh = Vec::with_capacity(reps);
    let mut r_mc120 = Vec::with_capacity(reps);
    let mut r_taglag = Vec::with_capacity(reps);

    for r in 0..reps {
        let us_pre = bench_replay_6max_preflop(iters)?;
        println!("{}", json!({"scenario": "replay_6max_preflop", "rep": r, "us_per_op": (us_pre * 10.0).round() / 10.0}));
        r_pre.push(us_pre);

        let us_hh = bench_hh_import_6max_full_hand(iters)?;
        println!("{}", json!({"scenario": "hh_import_6max_full_hand", "rep": r, "us_per_op": (us_hh * 10.0).round() / 10.0}));
        r_hh.push(us_hh);

        let hps_mc120 = bench_hu_mc120_random(2026 + r as u64, hu_deals)?;
        println!("{}", json!({"scenario": "hu_duplicate_mc120_random", "rep": r, "hands_per_sec": (hps_mc120 * 10.0).round() / 10.0}));
        r_mc120.push(hps_mc120);

        let hps_tl = bench_hu_mc120_tag_vs_lag(2026 + r as u64, (hu_deals / 4).max(100))?;
        println!("{}", json!({"scenario": "hu_duplicate_mc120_tag_vs_lag", "rep": r, "hands_per_sec": (hps_tl * 10.0).round() / 10.0}));
        r_taglag.push(hps_tl);
    }

    println!("{}", json!({"scenario": "replay_6max_preflop", "median_us_per_op": (median(r_pre) * 10.0).round() / 10.0}));
    println!("{}", json!({"scenario": "hh_import_6max_full_hand", "median_us_per_op": (median(r_hh) * 10.0).round() / 10.0}));
    println!("{}", json!({"scenario": "hu_duplicate_mc120_random", "median_hands_per_sec": (median(r_mc120) * 10.0).round() / 10.0}));
    println!("{}", json!({"scenario": "hu_duplicate_mc120_tag_vs_lag", "median_hands_per_sec": (median(r_taglag) * 10.0).round() / 10.0}));
    Ok(())
}
