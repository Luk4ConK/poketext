//! Track D diagnostic probe (stand-alone, not part of the desktop workspace).
//!
//! Re-runs the RNR arm of `poketext-bench` (same router config, same villain seeding, same
//! duplicate-match runner) and records what the bench cannot see because it deletes each
//! seed's in-memory DB:
//!   * the villain's per-node action counts (cumulative) at the end of the seed,
//!   * the router's RNR activations broken down by villain node and gate reason,
//!   * a per-hand timeline of the modeler's `drift_alert` (queried at the villain's first
//!     decision of every hand), i.e. the per-check false-alert rate, not only the end state,
//!   * the final profile summary (archetype probabilities, HUD).
//!
//! Usage: track-d-probe [--opponents csv] [--seeds N] [--deals N] [--seed-base U]
//!                      [--seed-stride U] [--out path.json]

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use poketext_core::schema::{DecisionResponse, GameState};
use poketext_core::{Decider, OpponentModel};
use poketext_engine::postflop_solver::PostflopDepthLimitedConfig;
use poketext_engine::router::HybridDecisionRouter;
use poketext_engine::subgame_cfr::RiverSolverConfig;
use poketext_storage::{OpponentModeler, PoketextDb};
use poketext_tables::{make_opponent, run_duplicate_match, MatchConfig, PokerAgent, RouterAgent};
use rayon::prelude::*;
use serde_json::{json, Value};

fn build_router(seed: u64) -> HybridDecisionRouter {
    // Identical to poketext-bench defaults used in track C.
    HybridDecisionRouter::with_config(
        RiverSolverConfig {
            iterations: 100,
            time_budget_ms: 250,
            max_combos_per_side: 70,
            ..Default::default()
        },
        PostflopDepthLimitedConfig {
            flop_iterations: 60,
            turn_iterations: 80,
            flop_runouts: 90,
            max_combos_per_side: 50,
            time_budget_ms: 250,
            ..Default::default()
        },
        "mixed",
        seed,
        100,
    )
}

fn build_villain(opponent: &str, seed: u64) -> Box<dyn PokerAgent> {
    let villain_seed = seed.wrapping_add(100);
    if opponent == "self_play" {
        let gto: Arc<dyn Decider> = Arc::new(build_router(villain_seed));
        Box::new(RouterAgent::new(gto, "Poketext_GTO_Villain"))
    } else {
        let kind = if opponent == "tilt" { "tilt_drift" } else { opponent };
        make_opponent(kind, villain_seed).expect("villain")
    }
}

#[derive(Default)]
struct Timeline {
    checks: u64,
    alerts: BTreeMap<String, u64>,
    alert_hands: Vec<u64>,
    first_alert_hand: Option<u64>,
}

struct ProbeVillain {
    inner: Box<dyn PokerAgent>,
    model: Arc<OpponentModeler>,
    seen: HashSet<String>,
    timeline: Arc<Mutex<Timeline>>,
}

impl PokerAgent for ProbeVillain {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn act(&mut self, state: &GameState) -> poketext_core::Result<DecisionResponse> {
        if self.seen.insert(state.hand_id.clone()) {
            let p = self.model.get_profile(&self.inner.name());
            let mut t = self.timeline.lock().unwrap();
            let hand_no = self.seen.len() as u64;
            t.checks += 1;
            if let Some(a) = p.get("drift_alert").and_then(Value::as_str) {
                *t.alerts.entry(a.to_string()).or_default() += 1;
                t.alert_hands.push(hand_no);
                if t.first_alert_hand.is_none() {
                    t.first_alert_hand = Some(hand_no);
                }
            }
        }
        self.inner.act(state)
    }
}

#[derive(Default)]
struct HeroStats {
    decisions: u64,
    active: u64,
    by_node: BTreeMap<String, u64>,
    by_reason: BTreeMap<String, u64>,
    p_sum: f64,
}

struct ProbeHero {
    inner: RouterAgent,
    stats: Arc<Mutex<HeroStats>>,
}

impl PokerAgent for ProbeHero {
    fn name(&self) -> String {
        self.inner.name()
    }
    fn act(&mut self, state: &GameState) -> poketext_core::Result<DecisionResponse> {
        let d = self.inner.act(state)?;
        let mut s = self.stats.lock().unwrap();
        s.decisions += 1;
        if d.metadata.get("rnr_active").and_then(Value::as_bool) == Some(true) {
            s.active += 1;
            let node = d.metadata.get("villain_node").and_then(Value::as_str).unwrap_or("?");
            *s.by_node.entry(node.to_string()).or_default() += 1;
            let reason = d.metadata.get("rnr_reason").and_then(Value::as_str).unwrap_or("?");
            *s.by_reason.entry(reason.to_string()).or_default() += 1;
            s.p_sum += d.metadata.get("rnr_p").and_then(Value::as_f64).unwrap_or(0.0);
        }
        Ok(d)
    }
}

fn run_one(opponent: &str, seed: u64, deals: usize) -> Value {
    let db = Arc::new(PoketextDb::open_memory().expect("db"));
    let model = Arc::new(OpponentModeler::new(db.clone()));
    let mut r = build_router(seed);
    r.opponent_modeler = Some(model.clone() as Arc<dyn OpponentModel>);
    r.enable_rnr = true;
    let router = Arc::new(r);
    let hero_stats = Arc::new(Mutex::new(HeroStats::default()));
    let mut hero = ProbeHero {
        inner: RouterAgent::new(router.clone() as Arc<dyn Decider>, "Poketext_Adaptive_RNR"),
        stats: hero_stats.clone(),
    };
    let timeline = Arc::new(Mutex::new(Timeline::default()));
    let inner = build_villain(opponent, seed);
    let villain_name = inner.name();
    let mut villain = ProbeVillain { inner, model: model.clone(), seen: HashSet::new(), timeline: timeline.clone() };
    let cfg = MatchConfig {
        num_deals: deals,
        duplicate: true,
        rake_pct: 0.0,
        rake_cap_bb: 0.0,
        seed,
        aivat_mc_samples: 120,
        table_id: format!("bench_rnr_{opponent}_{seed}"),
        ..Default::default()
    };
    let (summary, _) =
        run_duplicate_match(&mut hero, &mut villain, &cfg, Some(db.clone())).expect("match");

    let snap = db.get_player_snapshot(&villain_name).expect("snapshot");
    let prof = model.get_profile(&villain_name);
    let hs = hero_stats.lock().unwrap();
    let tl = timeline.lock().unwrap();
    let n_alert: u64 = tl.alerts.values().sum();
    let late_alerts = tl.alert_hands.iter().filter(|h| **h as f64 > 0.75 * tl.checks as f64).count();
    json!({
        "opponent": opponent,
        "seed": seed,
        "villain": villain_name,
        "hands": summary.hands,
        "aivat_dup_bb100": summary.aivat_duplicate_paired.map(|m| m.bb_per_100),
        "hero_decisions": hs.decisions,
        "rnr_active": hs.active,
        "rnr_rate": if hs.decisions > 0 { hs.active as f64 / hs.decisions as f64 } else { 0.0 },
        "rnr_mean_p_when_active": if hs.active > 0 { hs.p_sum / hs.active as f64 } else { 0.0 },
        "rnr_by_node": hs.by_node,
        "rnr_by_reason": hs.by_reason,
        "drift_checks": tl.checks,
        "drift_alert_checks": n_alert,
        "drift_alert_rate": if tl.checks > 0 { n_alert as f64 / tl.checks as f64 } else { 0.0 },
        "drift_alerts_by_kind": tl.alerts,
        "drift_first_alert_hand": tl.first_alert_hand,
        "drift_alerts_last_quarter": late_alerts,
        "final_drift_alert": prof.get("drift_alert"),
        "final_max_drift": prof.get("max_drift_score"),
        "dominant_archetype": prof.get("dominant_archetype"),
        "archetype_probs": prof.get("archetype_probs"),
        "hud": prof.get("hud_stats"),
        "big_pots_lost": prof.get("big_pots_lost"),
        "table_format": prof.get("table_format"),
        "node_stats": snap.get("node_stats"),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut opponents = vec!["self_play", "nit", "tag", "lag", "random", "calling_station", "tilt"]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let mut seeds = 16usize;
    let mut deals = 750usize;
    let mut base = 2026u64;
    let mut stride = 1000u64;
    let mut out = String::from("probe.json");
    let mut i = 1;
    while i < args.len() {
        let v = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--opponents" => opponents = v.split(',').map(|s| s.trim().to_string()).collect(),
            "--seeds" => seeds = v.parse().unwrap(),
            "--deals" => deals = v.parse().unwrap(),
            "--seed-base" => base = v.parse().unwrap(),
            "--seed-stride" => stride = v.parse().unwrap(),
            "--out" => out = v,
            other => panic!("unknown arg {other}"),
        }
        i += 2;
    }
    let jobs: Vec<(String, u64)> = opponents
        .iter()
        .flat_map(|o| (0..seeds).map(move |k| (o.clone(), base + k as u64 * stride)))
        .collect();
    let t0 = std::time::Instant::now();
    let results: Vec<Value> = jobs.par_iter().map(|(o, s)| run_one(o, *s, deals)).collect();
    eprintln!("probe done in {:.1}s", t0.elapsed().as_secs_f64());
    std::fs::write(&out, serde_json::to_string_pretty(&Value::Array(results)).unwrap()).unwrap();
}
