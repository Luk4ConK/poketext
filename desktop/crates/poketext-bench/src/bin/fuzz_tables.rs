//! Deterministic long-run invariant smoke test for custom tables and HU matches.
use std::sync::Arc;

use poketext_core::{PoketextError, Decider};
use poketext_core::schema::{DecisionResponse, GameState};
use poketext_tables::{run_duplicate_match, CustomTableManager, MatchConfig, RandomLegalBaseline};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn index(&mut self, n: usize) -> usize { (self.next() as usize) % n }
    fn range(&mut self, low: f64, high: f64) -> f64 { low + (self.next() as f64 / u64::MAX as f64) * (high - low) }
    fn chance(&mut self, p: f64) -> bool { self.range(0.0, 1.0) < p }
}

struct RandomDecider(AtomicU64);
impl Decider for RandomDecider {
    fn decide(&self, s: &GameState) -> Result<DecisionResponse, PoketextError> {
        let mut x = self.0.fetch_add(0x9e3779b97f4a7c15, Ordering::Relaxed);
        x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
        let la = &s.legal_actions[x as usize % s.legal_actions.len()];
        let a = la.action;
        let amount = if a.is_aggressive() { la.min_amount + ((x >> 11) as f64 / ((1u64 << 53) as f64)) * (la.max_amount - la.min_amount).max(0.0) } else { la.min_amount };
        Ok(DecisionResponse { hand_id: s.hand_id.clone(), recommended_action: a, amount,
            strategy: vec![(a.as_str().into(), 1.0)], action_evs: vec![], engine_tier: "fuzz".into(),
            exploitability_pct_pot: None, iterations: 1, latency_ms: 0.0, metadata: Default::default() })
    }
}

fn main() -> Result<(), PoketextError> {
    let seed = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0xA11CE);
    let hands = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(100_000usize);
    let mut rng = Rng(seed.max(1));
    let mgr = CustomTableManager::new(Arc::new(RandomDecider(AtomicU64::new(seed))), None, None, None, seed);
    let mut completed = 0usize;
    let mut actions_total = 0usize;
    for hand in 0..hands {
        let n = 2 + rng.index(8);
        let mut seats = Vec::with_capacity(n);
        let mut initial = 0.0;
        for i in 0..n {
            let stack = rng.range(2.0, 300.0);
            let controller = "ai_rta";
            initial += stack;
            seats.push(json!({"player_id": format!("P{i}"), "controller": controller, "stack_bb": stack}));
        }
        let rake_pct = rng.range(0.0, 0.08);
        let cap = rng.range(0.0, 5.0);
        let no_flop_no_drop = rng.chance(0.5);
        let table = mgr.create_table(&json!({"name":"fuzz", "seats": seats, "ante": rng.range(0.0, 0.2), "straddle": rng.chance(0.3), "rake_pct": rake_pct, "rake_cap_bb": cap, "no_flop_no_drop": no_flop_no_drop}))?;
        let id = table["session_id"].as_str().unwrap().to_owned();
        let mut state = table;
        for _ in 0..300 {
            if state["finished"] == true { break; }
            let previous = state.clone();
            state = mgr.step_simulation(&id, true, false)?;
            let live_stacks: f64 = state["seats"].as_array().unwrap().iter().map(|s| s["stack_bb"].as_f64().unwrap()).sum();
            let pot = state["pot_bb"].as_f64().unwrap_or(0.0);
            let paid_rake = state["rake_bb"].as_f64().unwrap_or(0.0);
            assert!((live_stacks + pot + paid_rake - initial).abs() < 0.08,
                "action chip drift: stacks={live_stacks} pot={pot} rake={paid_rake} initial={initial}; seed={seed} hand={hand}");
            if rng.index(100) == 0 && state["can_undo"] == true {
                state = mgr.undo(&id)?;
                assert_eq!(state, previous, "undo state mismatch; seed={seed} hand={hand}");
                state = mgr.step_simulation(&id, true, false)?;
            }
        }
        assert_eq!(state["finished"], true, "seed={seed} hand={hand}");
        actions_total += state["actions"].as_array().map_or(0, Vec::len);
        let stacks: f64 = state["seats"].as_array().unwrap().iter().map(|s| {
            let v = s["stack_bb"].as_f64().unwrap();
            assert!(v >= -1e-8, "negative stack {v}; seed={seed} hand={hand}"); v
        }).sum();
        let rake = state["rake_bb"].as_f64().unwrap();
        // Public rake_bb is rounded to 0.001 bb by serialization.
        assert!(rake >= -1e-9 && rake <= cap + 0.00051, "rake={rake} cap={cap}");
        if no_flop_no_drop && state["board"].as_array().is_none_or(|b| b.len() < 3) {
            assert!(rake.abs() < 0.00051, "no-flop-no-drop rake={rake}; seed={seed} hand={hand}");
        }
        let net: f64 = state["seats"].as_array().unwrap().iter().map(|s| s["net_bb_last_hand"].as_f64().unwrap()).sum();
        assert!((net + rake).abs() < 0.08, "net={net} rake={rake}; seed={seed} hand={hand}");
        assert!((stacks + rake - initial).abs() < 0.08, "stacks={stacks} initial={initial} rake={rake}; seed={seed} hand={hand}");
        completed += 1;
        mgr.remove_session(&id);
        if completed.is_multiple_of(10_000) { eprintln!("completed={completed} seed={seed}"); }
    }
    let mut hero = RandomLegalBaseline::new(seed ^ 0xD00D);
    let mut villain = RandomLegalBaseline::new(seed ^ 0xBEEF);
    let cfg = MatchConfig { num_deals: 1_000, duplicate: true, seed: seed ^ 0x12345, rake_pct: 0.0, rake_cap_bb: 0.0, ..MatchConfig::default() };
    let (_, outcomes) = run_duplicate_match(&mut hero, &mut villain, &cfg, None)?;
    assert_eq!(outcomes.len(), 2_000);
    for pair in outcomes.as_chunks::<2>().0 {
        assert_eq!(pair[0].deal_id, pair[1].deal_id);
        assert_ne!(pair[0].seat_assignment, pair[1].seat_assignment);
    }
    println!("{{\"seed\":{seed},\"custom_hands\":{completed},\"custom_actions\":{actions_total},\"hu_duplicate_deals\":1000,\"hu_outcomes\":{}}}", outcomes.len());
    Ok(())
}
