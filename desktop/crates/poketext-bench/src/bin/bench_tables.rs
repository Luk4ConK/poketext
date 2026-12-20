//! Release throughput benchmark for the table engines (Track A before/after measurements).
//!
//! Usage: `bench_tables [seed] [custom_hands] [hu_deals] [reps]`
//! Prints one JSON line per scenario and repetition, plus the median hands/sec per scenario.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use poketext_core::schema::{DecisionResponse, GameState};
use poketext_core::{Decider, PoketextError};
use poketext_tables::{run_duplicate_match, CustomTableManager, MatchConfig, RandomLegalBaseline};
use serde_json::json;

/// Uniform random legal action (deterministic xorshift stream).
struct RandomDecider(AtomicU64);
impl Decider for RandomDecider {
    fn decide(&self, s: &GameState) -> Result<DecisionResponse, PoketextError> {
        let mut x = self.0.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let la = &s.legal_actions[x as usize % s.legal_actions.len()];
        let a = la.action;
        let u = (x >> 11) as f64 / ((1u64 << 53) as f64);
        let amount = if a.is_aggressive() { la.min_amount + u * (la.max_amount - la.min_amount).max(0.0) } else { la.min_amount };
        Ok(DecisionResponse {
            hand_id: s.hand_id.clone(),
            recommended_action: a,
            amount,
            strategy: vec![(a.as_str().into(), 1.0)],
            action_evs: vec![],
            engine_tier: "bench".into(),
            exploitability_pct_pot: None,
            iterations: 1,
            latency_ms: 0.0,
            metadata: Default::default(),
        })
    }
}

fn custom_hands_per_sec(seed: u64, hands: usize, controllers: &[&str]) -> Result<f64, PoketextError> {
    let mgr = CustomTableManager::new(Arc::new(RandomDecider(AtomicU64::new(seed))), None, None, None, seed);
    let seats: Vec<_> = controllers
        .iter()
        .enumerate()
        .map(|(i, c)| json!({"player_id": format!("P{i}"), "controller": c, "stack_bb": 100.0}))
        .collect();
    let t = mgr.create_table(&json!({"seats": seats, "hero_seat": 0, "advisor_enabled": false, "ante": 0.1, "rake_pct": 0.05, "rake_cap_bb": 3.0}))?;
    let sid = t["session_id"].as_str().unwrap().to_owned();
    let start = Instant::now();
    let mut done = 0usize;
    while done < hands {
        let s = mgr.next_hand(&sid, None)?;
        assert_eq!(s["finished"], true, "bench hands must complete without human seats");
        done += 1;
    }
    Ok(done as f64 / start.elapsed().as_secs_f64())
}

fn hu_hands_per_sec(seed: u64, deals: usize, mc: usize) -> Result<f64, PoketextError> {
    let mut hero = RandomLegalBaseline::new(seed ^ 0xD00D);
    let mut villain = RandomLegalBaseline::new(seed ^ 0xBEEF);
    let cfg = MatchConfig { num_deals: deals, duplicate: true, seed, rake_pct: 0.05, rake_cap_bb: 3.0, aivat_mc_samples: mc, ..MatchConfig::default() };
    let start = Instant::now();
    let (_, outcomes) = run_duplicate_match(&mut hero, &mut villain, &cfg, None)?;
    Ok(outcomes.len() as f64 / start.elapsed().as_secs_f64())
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> Result<(), PoketextError> {
    let arg = |i: usize, d: u64| std::env::args().nth(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let seed = arg(1, 2026);
    let custom_hands = arg(2, 20_000) as usize;
    let hu_deals = arg(3, 5_000) as usize;
    let reps = arg(4, 5) as usize;
    let six_ai = ["ai_rta"; 6];
    let six_bots = ["bot_tag", "bot_lag", "bot_calling_station", "bot_nit", "bot_tilt", "ai_rta"];
    let nine_ai = ["ai_rta"; 9];
    type Scenario<'a> = (&'a str, Box<dyn Fn(u64) -> Result<f64, PoketextError> + 'a>);
    let scenarios: Vec<Scenario> = vec![
        ("custom_6max_random_ai", Box::new(|s| custom_hands_per_sec(s, custom_hands, &six_ai))),
        ("custom_6max_bots", Box::new(|s| custom_hands_per_sec(s, custom_hands, &six_bots))),
        ("custom_9max_random_ai", Box::new(|s| custom_hands_per_sec(s, custom_hands, &nine_ai))),
        ("hu_duplicate_mc200", Box::new(|s| hu_hands_per_sec(s, hu_deals, 200))),
        ("hu_duplicate_mc0", Box::new(|s| hu_hands_per_sec(s, hu_deals, 0))),
    ];
    for (name, f) in &scenarios {
        let mut rates = Vec::with_capacity(reps);
        for r in 0..reps {
            let hps = f(seed + r as u64)?;
            println!("{}", json!({"scenario": name, "rep": r, "hands_per_sec": (hps * 10.0).round() / 10.0}));
            rates.push(hps);
        }
        println!("{}", json!({"scenario": name, "median_hands_per_sec": (median(rates) * 10.0).round() / 10.0}));
    }
    Ok(())
}
