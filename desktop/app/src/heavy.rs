//! Ports of `api.py::_handle_solve_spot` and `api.py::_handle_run_benchmark`.
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use anyhow::{anyhow, bail, Result};
use poketext_core::cards::card_from_str;
use poketext_core::{Decider, HandStore, OpponentModel};
use poketext_engine::grid::solve_spot_json;
use poketext_engine::postflop_solver::{DepthLimitedPostflopSolver, PostflopDepthLimitedConfig};
use poketext_engine::ranges::HandRange;
use poketext_engine::router::HybridDecisionRouter;
use poketext_engine::subgame_cfr::{RiverDCFRSolver, RiverSolveResult, RiverSolverConfig};
use poketext_storage::{OpponentModeler, PoketextDb};
use poketext_tables::{make_opponent, run_duplicate_match, MatchConfig, PokerAgent, RouterAgent};
use serde_json::{json, Value};

fn num(v: &Value, k: &str, d: f64) -> Result<f64> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(d),
        Some(Value::Number(n)) => n.as_f64().ok_or_else(|| anyhow!("invalid {k}")),
        Some(Value::String(s)) => s.trim().parse().map_err(|_| anyhow!("could not convert string to float: '{s}'")),
        Some(Value::Bool(b)) => Ok(*b as i64 as f64),
        Some(other) => bail!("invalid {k}: {other}"),
    }
}

/// Python `int(payload.get(k, d))`: integral numbers as-is, floats truncate toward zero, strings
/// must be integer literals (so `"2.5"` fails like CPython), `null` keeps the default.
fn int_param(v: &Value, k: &str, d: i64) -> Result<i64> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(d),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|x| x.is_finite()).map(|x| x.trunc() as i64))
            .ok_or_else(|| anyhow!("invalid {k}: {n}")),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| anyhow!("invalid literal for int() with base 10: '{s}'")),
        Some(Value::Bool(b)) => Ok(*b as i64),
        Some(other) => bail!("int() argument must be a string or a number, not {other}"),
    }
}

fn truthy(v: Option<&Value>, d: bool) -> bool {
    match v {
        None => d,
        Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn text(v: &Value, k: &str) -> Result<String> {
    match v.get(k) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(other) => Ok(other.to_string()),
        None => bail!("'{k}'"),
    }
}

/// Run two independent jobs at the same time, `b` on its own thread.
///
/// Deliberately not `rayon::join`: the engine solves a turn on one core when it is called from a
/// Rayon worker, which made the Arena slower than this and the Solver Lab turn comparison slower
/// than no parallelism at all (see `reports/track_q4_app_max_perf.md`). A worker waiting inside one
/// job could also pick up the whole other job and overrun the time budget of the solve it paused.
fn in_parallel<A, B: Send>(a: impl FnOnce() -> A, b: impl FnOnce() -> B + Send) -> (A, B) {
    std::thread::scope(|scope| {
        let b = scope.spawn(b);
        let a = a();
        (a, b.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

pub fn parse_cards_compact(text: &str) -> Result<Vec<u8>> {
    let cleaned: String = text.chars().filter(|c| !matches!(c, ' ' | ',' | '/')).collect();
    let chars: Vec<char> = cleaned.chars().collect();
    if !chars.len().is_multiple_of(2) {
        bail!("Invalid card string: {text:?}");
    }
    chars
        .chunks(2)
        .map(|p| card_from_str(&p.iter().collect::<String>()).map_err(|e| anyhow!("{e}")))
        .collect()
}

pub fn solve_spot(payload: &Value) -> Result<Value> {
    let board_txt = text(payload, "board")?;
    let board = parse_cards_compact(&board_txt)?;
    if !(3..=5).contains(&board.len()) {
        bail!("Board must contain 3 (Flop), 4 (Turn), or 5 (River) cards");
    }
    if board.iter().collect::<HashSet<_>>().len() != board.len() {
        bail!("Duplicate cards in board: {board_txt:?}");
    }
    let oop = HandRange::from_notation(&text(payload, "oop_range")?, board.iter().copied())?;
    let ip = HandRange::from_notation(&text(payload, "ip_range")?, board.iter().copied())?;
    let pot = num(payload, "pot", 20.0)?;
    if !pot.is_finite() || pot <= 0.0 {
        bail!("pot must be a positive finite number");
    }
    let stack = num(payload, "effective_stack", 40.0)?;
    if !stack.is_finite() || stack <= 0.0 {
        bail!("effective_stack must be a positive finite number");
    }
    let acting_raw = int_param(payload, "acting_player", 0)?;
    if acting_raw != 0 && acting_raw != 1 {
        bail!("acting_player must be 0 (OOP) or 1 (IP)");
    }
    let acting = acting_raw as usize;
    let bet_sizes: Vec<f64> = match payload.get("bet_sizes") {
        Some(Value::Array(a)) if !a.is_empty() => a
            .iter()
            .map(|x| {
                let v = x.as_f64().ok_or_else(|| anyhow!("invalid bet size {x}"))?;
                if !v.is_finite() || v <= 0.0 {
                    bail!("bet sizes must be positive finite numbers");
                }
                Ok(v)
            })
            .collect::<Result<_>>()?,
        _ => vec![0.5, 1.0],
    };
    let rake_pct = num(payload, "rake_pct", 0.0)?;
    let rake_cap = num(payload, "rake_cap", 0.0)?;
    if !rake_pct.is_finite() || !(0.0..=1.0).contains(&rake_pct) {
        bail!("rake_pct must be between 0.0 and 1.0");
    }
    if !rake_cap.is_finite() || rake_cap < 0.0 {
        bail!("rake_cap must be >= 0.0");
    }
    let rnr_p = num(payload, "rnr_p", 0.0)?;
    if !rnr_p.is_finite() || !(0.0..=1.0).contains(&rnr_p) {
        bail!("rnr_p must be between 0.0 and 1.0");
    }
    let bias_val = payload
        .get("villain_bias")
        .or_else(|| payload.get("villain_action_bias"));
    let bias: Option<BTreeMap<String, f64>> = match bias_val {
        Some(Value::Object(m)) if !m.is_empty() => Some(
            m.iter()
                .map(|(k, v)| {
                    let val = v.as_f64().ok_or_else(|| anyhow!("invalid bias {k}"))?;
                    if !val.is_finite() || val < 0.0 {
                        bail!("bias {k} must be a non-negative finite number");
                    }
                    Ok((k.clone(), val))
                })
                .collect::<Result<_>>()?,
        ),
        _ => None,
    };
    let iterations = int_param(payload, "iterations", 250)?.clamp(1, 5000) as usize;
    let compare = truthy(payload.get("compare_gto_vs_rnr"), false);

    let run_once = |p: f64, b: Option<&BTreeMap<String, f64>>| -> Result<(&'static str, RiverSolveResult, Option<String>, bool)> {
        Ok(match board.len() {
            5 => {
                let solver = RiverDCFRSolver::new(RiverSolverConfig {
                    bet_sizes_pot: bet_sizes.clone(),
                    iterations,
                    target_exploitability_pct: 0.15,
                    time_budget_ms: 4000,
                    max_combos_per_side: 160,
                    ..Default::default()
                });
                let r = solver.solve(&board, &oop, &ip, pot, stack, acting, 0.0, 0.0, 0, 0, None, rake_pct, rake_cap, p, b, None)?;
                ("river", r, None, false)
            }
            4 => {
                let dl = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
                    turn_bet_sizes_pot: bet_sizes.clone(),
                    turn_iterations: iterations.min(220),
                    max_combos_per_side: 120,
                    time_budget_ms: 4000,
                    ..Default::default()
                });
                let r = dl.solve_turn(&board, &oop, &ip, pot, stack, acting, 0.0, 0.0, 0, 0, None, rake_pct, rake_cap, p, b, None, None)?;
                ("turn", r, None, false)
            }
            _ => {
                let dl = DepthLimitedPostflopSolver::new(PostflopDepthLimitedConfig {
                    flop_bet_sizes_pot: bet_sizes.clone(),
                    flop_iterations: iterations.min(180),
                    max_combos_per_side: 100,
                    // The Rust kernel is always available: exact runouts like Python with the C++ DLL.
                    flop_runouts: 1176,
                    time_budget_ms: 4000,
                    ..Default::default()
                });
                let (r, iso, hit) = dl.solve_flop(&board, &oop, &ip, pot, stack, acting, 0.0, 0.0, 0, 0, None, rake_pct, rake_cap, p, b, None, None, "default")?;
                ("flop", r, Some(iso), hit)
            }
        })
    };

    let primary = || run_once(rnr_p, bias.as_ref());
    let baseline = || run_once(0.0, None);
    let (primary, baseline) = if !compare || rnr_p <= 0.0 || bias.is_none() {
        (primary(), None)
    } else if board.len() == 5 {
        // A river solve takes about a millisecond: starting a thread costs more than it saves.
        (primary(), Some(baseline()))
    } else {
        let (primary, baseline) = in_parallel(primary, baseline);
        (primary, Some(baseline))
    };
    let (street, res, iso, hit) = primary?;
    let gto = baseline.transpose()?.map(|(_, gto, _, _)| gto);
    Ok(solve_spot_json(&res, street, &board, iso.as_deref(), hit, pot, stack, gto.as_ref()))
}

fn bench_router(seed: u64) -> HybridDecisionRouter {
    HybridDecisionRouter::with_config(
        RiverSolverConfig { iterations: 100, time_budget_ms: 250, max_combos_per_side: 70, ..Default::default() },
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

/// Arena arm A: pure GTO, nothing persisted.
fn gto_arm(villain: &mut dyn PokerAgent, cfg: &MatchConfig) -> Result<Value> {
    let gto: Arc<dyn Decider> = Arc::new(bench_router(cfg.seed));
    let mut hero = RouterAgent::new(gto, "Poketext_GTO_Pure");
    let (summary, _) = run_duplicate_match(&mut hero, villain, cfg, None)?;
    Ok(summary.to_value())
}

/// Arena arm B: adaptive RNR against the opponent model, which learns from every persisted hand.
fn rnr_arm(villain: &mut dyn PokerAgent, cfg: &MatchConfig, db: &Arc<PoketextDb>, model: &Arc<OpponentModeler>) -> Result<Value> {
    let mut router = bench_router(cfg.seed);
    router.opponent_modeler = Some(model.clone() as Arc<dyn OpponentModel>);
    router.enable_rnr = true;
    let router = Arc::new(router);
    let mut hero = RouterAgent::new(router.clone(), "Poketext_Adaptive_RNR");
    let store: Arc<dyn HandStore> = db.clone();
    let (summary, _) = run_duplicate_match(&mut hero, villain, cfg, Some(store))?;
    let mut out = summary.to_value();
    let activations = router.metrics().get("rnr_activations").cloned().unwrap_or(json!(0));
    if let Some(o) = out.as_object_mut() {
        o.insert("rnr_activations".into(), activations);
    }
    Ok(out)
}

pub fn run_benchmark(payload: &Value, db: Option<&Arc<PoketextDb>>, model: Option<&Arc<OpponentModeler>>) -> Result<Value> {
    let kind = match payload.get("opponent") {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => "calling_station".into(),
    };
    let deals = int_param(payload, "deals", 40)?.clamp(10, 200) as usize;
    let rake_pct = num(payload, "rake_pct", 0.05)?;
    let rake_cap_bb = num(payload, "rake_cap_bb", 3.0)?;
    let seed = int_param(payload, "seed", 2026)? as u64;
    let ab_mode = truthy(payload.get("ab_compare_rnr"), true);
    // An unknown opponent fails here, before either arm plays a hand.
    let mut villain_a = make_opponent(&kind, seed.wrapping_add(100))?;
    let mut villain_b = make_opponent(&kind, seed.wrapping_add(100))?;
    let cfg = |arm: &str| MatchConfig {
        num_deals: deals,
        duplicate: true,
        rake_pct,
        rake_cap_bb,
        seed,
        aivat_mc_samples: 120,
        table_id: format!("bench_{arm}_{kind}_{seed}"),
        ..Default::default()
    };
    // The arms share nothing: each has its own router, opponent and random streams, and only arm B
    // reads or writes the opponent model. Hands inside an arm stay sequential, because the router's
    // and the opponent's random streams and the flop cache carry over from one hand to the next.
    let mut arm_a = || gto_arm(villain_a.as_mut(), &cfg("gto"));
    let adaptive = db.zip(model).filter(|_| ab_mode);
    let (a, b) = match adaptive {
        None => (arm_a(), None),
        Some((db, model)) => {
            let (a, b) = in_parallel(arm_a, || rnr_arm(villain_b.as_mut(), &cfg("rnr"), db, model));
            (a, Some(b))
        }
    };

    // Saved in this order once both arms are done, so the history lists arm A first.
    let a = a?;
    if let Some(db) = db {
        db.record_benchmark_run(&format!("GTO vs {kind} ({}h)", deals * 2), &a)?;
    }
    let mut out = serde_json::Map::new();
    out.insert("arm_a_gto".into(), a);
    if let (Some((db, model)), Some(b)) = (adaptive, b) {
        let b = b?;
        out.insert("villain_profile_after_match".into(), model.get_profile(&villain_b.name()));
        db.record_benchmark_run(&format!("Adaptive RNR vs {kind} ({}h)", deals * 2), &b)?;
        out.insert("arm_b_rnr".into(), b);
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_river_spot() {
        let out = solve_spot(&json!({"board": "AsKd7c2s9h", "oop_range": "AA,KK,76s", "ip_range": "JJ,TT,AJs", "pot": 20, "effective_stack": 40, "iterations": 60})).unwrap();
        assert_eq!(out["street"], "river");
        assert_eq!(out["grid_13x13"].as_array().unwrap().len(), 13);
        assert!(solve_spot(&json!({"board": "AsAs7c", "oop_range": "AA", "ip_range": "KK"})).is_err());
    }

    #[test]
    fn solve_flop_spot_with_rnr_comparison() {
        let out = solve_spot(&json!({"board": "Ks7d2c", "oop_range": "AA,KQs,76s", "ip_range": "QQ,AJs", "iterations": 30,
            "rnr_p": 0.5, "villain_bias": {"fold": 0.8, "call": 0.15, "raise": 0.05}, "compare_gto_vs_rnr": true})).unwrap();
        assert_eq!(out["street"], "flop");
        assert!(out.get("gto_comparison").is_some(), "{out}");
    }

    /// Drop the fields that are measurements and not results.
    fn without_timing(mut v: Value) -> Value {
        match &mut v {
            Value::Object(o) => {
                o.retain(|k, _| !k.contains("latency") && k != "avg_decision_ms");
                o.values_mut().for_each(|x| *x = without_timing(x.take()));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| *x = without_timing(x.take())),
            _ => {}
        }
        v
    }

    fn fresh_model() -> (Arc<PoketextDb>, Arc<OpponentModeler>) {
        let db = Arc::new(PoketextDb::open_memory().unwrap());
        (db.clone(), Arc::new(OpponentModeler::new(db)))
    }

    #[test]
    fn parallel_arena_arms_equal_sequential_arms() {
        for (kind, seed) in [("calling_station", 2026u64), ("tilt_drift", 7), ("lag", 99)] {
            let cfg = |arm: &str| MatchConfig {
                num_deals: 24,
                duplicate: true,
                rake_pct: 0.05,
                rake_cap_bb: 3.0,
                seed,
                aivat_mc_samples: 120,
                table_id: format!("bench_{arm}_{kind}_{seed}"),
                ..Default::default()
            };
            let villain = || make_opponent(kind, seed + 100).unwrap();
            let (db, model) = fresh_model();
            let a = gto_arm(villain().as_mut(), &cfg("gto")).unwrap();
            let b = rnr_arm(villain().as_mut(), &cfg("rnr"), &db, &model).unwrap();
            let profile = model.get_profile(&villain().name());

            let (db, model) = fresh_model();
            let payload = json!({"opponent": kind, "deals": 24, "seed": seed});
            let both = run_benchmark(&payload, Some(&db), Some(&model)).unwrap();
            assert_eq!(without_timing(both["arm_a_gto"].clone()), without_timing(a.clone()), "{kind}: arm A");
            assert_eq!(without_timing(both["arm_b_rnr"].clone()), without_timing(b), "{kind}: arm B");
            assert_eq!(without_timing(both["villain_profile_after_match"].clone()), without_timing(profile), "{kind}: profile");
            let keys: Vec<&String> = both.as_object().unwrap().keys().collect();
            assert_eq!(keys, ["arm_a_gto", "villain_profile_after_match", "arm_b_rnr"]);
            // Newest first: arm A is saved before arm B, whichever finished first.
            let runs = db.list_benchmark_runs(10).unwrap();
            let names: Vec<&str> = runs.as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
            assert_eq!(names, [format!("Adaptive RNR vs {kind} (48h)"), format!("GTO vs {kind} (48h)")]);

            let alone = run_benchmark(&json!({"opponent": kind, "deals": 24, "seed": seed, "ab_compare_rnr": false}), Some(&db), Some(&model)).unwrap();
            assert_eq!(without_timing(alone["arm_a_gto"].clone()), without_timing(a), "{kind}: arm A alone");
            assert!(alone.get("arm_b_rnr").is_none());
        }
    }

    #[test]
    fn gto_comparison_equals_two_separate_solves() {
        for board in ["Ks7d2c", "Ks7d2c9h", "Ks7d2c9h4s"] {
            let mut spot = json!({"board": board, "oop_range": "AA,KQs,76s,T9s", "ip_range": "QQ,AJs,KJs,98s", "iterations": 60,
                "rake_pct": 0.05, "rake_cap": 3.0, "rnr_p": 0.5, "villain_bias": {"fold": 0.8, "call": 0.15, "raise": 0.05},
                "compare_gto_vs_rnr": true});
            let mut both = without_timing(solve_spot(&spot).unwrap());
            let cmp = both.as_object_mut().unwrap().remove("gto_comparison").unwrap();
            spot["compare_gto_vs_rnr"] = json!(false);
            assert_eq!(both, without_timing(solve_spot(&spot).unwrap()), "{board}: RNR solve");
            spot["rnr_p"] = json!(0.0);
            let gto = solve_spot(&spot).unwrap();
            for (in_comparison, alone) in [("gto_oop_ev", "oop_ev"), ("gto_ip_ev", "ip_ev"),
                ("gto_exploitability_pct_pot", "exploitability_pct_pot"), ("gto_aggregate_strategy", "aggregate_strategy")] {
                assert_eq!(cmp[in_comparison], gto[alone], "{board}: {alone}");
            }
        }
    }

    #[test]
    fn a_panic_in_the_second_job_reaches_the_caller() {
        assert_eq!(in_parallel(|| 1, || 2), (1, 2));
        assert!(std::panic::catch_unwind(|| in_parallel(|| 1, || panic!("arm B"))).is_err());
    }

    #[test]
    fn benchmark_without_db_runs_arm_a() {
        let out = run_benchmark(&json!({"opponent": "calling_station", "deals": 10}), None, None).unwrap();
        assert!(out.get("arm_a_gto").is_some());
        assert!(out.get("arm_b_rnr").is_none());
    }
}
