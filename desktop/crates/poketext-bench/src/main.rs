mod report;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use poketext_core::{Decider, HandStore, OpponentModel};
use poketext_engine::postflop_solver::PostflopDepthLimitedConfig;
use poketext_engine::router::HybridDecisionRouter;
use poketext_engine::subgame_cfr::RiverSolverConfig;
use poketext_storage::{OpponentModeler, PoketextDb};
use poketext_tables::stats::{estimate_from_paired_deals, summarize_match, HandOutcome};
use poketext_tables::{make_opponent, run_duplicate_match, MatchConfig, PokerAgent, RouterAgent};
use rayon::prelude::*;
use serde_json::Value;

use crate::report::{
    detect_anomalies, render_markdown, BenchConfigJson, BenchmarkReport, MatchupResult,
    PairedDelta, SeedSummary, VillainModelSummary,
};

const ALL_OPPONENTS: [&str; 7] = [
    "self_play",
    "calling_station",
    "nit",
    "random",
    "tag",
    "lag",
    "tilt",
];

#[derive(Debug, Clone)]
struct CliConfig {
    deals_per_seed: usize,
    seeds: usize,
    seed_base: u64,
    seed_stride: u64,
    opponents: Vec<String>,
    arms: Vec<String>,
    self_play_rnr: bool,
    rake_pct: f64,
    rake_cap_bb: f64,
    time_budget_secs: u64,
    solver_time_budget_ms: u64,
    river_iterations: usize,
    turn_iterations: usize,
    flop_iterations: usize,
    flop_runouts: usize,
    river_max_combos: usize,
    postflop_max_combos: usize,
    equity_samples: usize,
    aivat_mc_samples: usize,
    sampling_mode: String,
    db_mode: String,
    threads: usize,
    json_out: PathBuf,
    md_out: PathBuf,
    raw_command: String,
}

impl Default for CliConfig {
    fn default() -> Self {
        Self {
            deals_per_seed: 625, // 1,250 hands/seed * 16 seeds = 20,000 hands/arm
            seeds: 16,
            seed_base: 2026,
            seed_stride: 1000,
            opponents: ALL_OPPONENTS.iter().map(|s| (*s).to_string()).collect(),
            arms: vec!["gto".into(), "rnr".into()],
            self_play_rnr: false,
            rake_pct: 0.0,
            rake_cap_bb: 0.0,
            time_budget_secs: 0,
            solver_time_budget_ms: 250,
            river_iterations: 100,
            turn_iterations: 80,
            flop_iterations: 60,
            flop_runouts: 90,
            river_max_combos: 70,
            postflop_max_combos: 50,
            equity_samples: 100,
            aivat_mc_samples: 120,
            sampling_mode: "mixed".into(),
            db_mode: "memory".into(),
            threads: 0,
            json_out: PathBuf::from("reports/benchmark_results.json"),
            md_out: PathBuf::from("reports/track_c_benchmarks.md"),
            raw_command: String::new(),
        }
    }
}

fn print_usage() {
    eprintln!(
        "poketext-bench — Release HU Duplicate + AIVAT Benchmark Harness (Track C)

USAGE:
  poketext-bench [OPTIONS]

OPTIONS:
  --deals, --deals-per-seed <N>     Duplicate deals per seed (2*N hands/seed) [default: 625]
  --seeds <N>                       Number of independent seeds per matchup [default: 16]
  --seed-base <U64>                 Starting RNG seed [default: 2026]
  --seed-stride <U64>               Seed increment between seeds [default: 1000]
  --opponents <CSV>                 Subset of: self_play,calling_station,nit,random,tag,lag,tilt
  --arms <CSV>                      Subset of: gto,rnr [default: gto,rnr]
  --self-play-rnr                   Also run adaptive-RNR vs GTO in self_play
  --time-budget-secs <N>            Global wall-clock budget in seconds (0 = unlimited) [default: 0]
  --solver-time-budget-ms <N>       Per-decision solver time budget in ms [default: 250]
  --river-iters <N>                 River DCFR iterations [default: 100]
  --turn-iters <N>                  Turn DCFR iterations [default: 80]
  --flop-iters <N>                  Flop DCFR iterations [default: 60]
  --flop-runouts <N>                Flop sampled runouts [default: 90]
  --river-max-combos <N>            River max combos per side [default: 70]
  --postflop-max-combos <N>         Flop/turn max combos per side [default: 50]
  --equity-samples <N>              Router equity fallback samples [default: 100]
  --aivat-mc-samples <N>            AIVAT MC equity samples [default: 120]
  --sampling-mode <mixed|argmax>    Router action sampling mode [default: mixed]
  --rake-pct <F64>                  Rake percentage (0.0 = rake-free zero-sum) [default: 0.0]
  --rake-cap-bb <F64>               Rake cap in BB [default: 0.0]
  --db-mode <memory|temp-file>      Temp PoketextDb backing for RNR arm [default: memory]
  --threads <N>                     Rayon worker threads (0 = all logical cores) [default: 0]
  --json-out <PATH>                 JSON report path [default: reports/benchmark_results.json]
  --md-out <PATH>                   Markdown report path [default: reports/track_c_benchmarks.md]
  -h, --help                        Show this help message"
    );
}

fn canonical_opponent(name: &str) -> Result<String> {
    let k = name.trim().to_lowercase();
    match k.as_str() {
        "tag" | "lag" | "nit" | "calling_station" | "random" | "self_play" => Ok(k),
        "tilt" | "tilt_drift" => Ok("tilt".into()),
        _ => bail!("Unknown opponent '{name}'. Expected one of: {}", ALL_OPPONENTS.join(", ")),
    }
}

fn parse_args() -> Result<CliConfig> {
    let argv: Vec<String> = env::args().collect();
    let mut cfg = CliConfig {
        raw_command: argv.join(" "),
        ..CliConfig::default()
    };

    let mut i = 1;
    while i < argv.len() {
        let arg = argv[i].as_str();
        let next = |idx: &mut usize, flag: &str| -> Result<String> {
            *idx += 1;
            argv.get(*idx)
                .cloned()
                .ok_or_else(|| anyhow!("Missing value for {flag}"))
        };
        match arg {
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            "--deals" | "--deals-per-seed" => cfg.deals_per_seed = next(&mut i, arg)?.parse()?,
            "--seeds" => cfg.seeds = next(&mut i, arg)?.parse()?,
            "--seed-base" => cfg.seed_base = next(&mut i, arg)?.parse()?,
            "--seed-stride" => cfg.seed_stride = next(&mut i, arg)?.parse()?,
            "--opponents" => {
                let raw = next(&mut i, arg)?;
                cfg.opponents = raw
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(canonical_opponent)
                    .collect::<Result<Vec<_>>>()?;
            }
            "--arms" => {
                let raw = next(&mut i, arg)?;
                cfg.arms = raw
                    .split(',')
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                for a in &cfg.arms {
                    if a != "gto" && a != "rnr" {
                        bail!("Unknown arm '{a}'. Expected 'gto' or 'rnr'");
                    }
                }
            }
            "--self-play-rnr" => cfg.self_play_rnr = true,
            "--time-budget-secs" => cfg.time_budget_secs = next(&mut i, arg)?.parse()?,
            "--solver-time-budget-ms" => cfg.solver_time_budget_ms = next(&mut i, arg)?.parse()?,
            "--river-iters" => cfg.river_iterations = next(&mut i, arg)?.parse()?,
            "--turn-iters" => cfg.turn_iterations = next(&mut i, arg)?.parse()?,
            "--flop-iters" => cfg.flop_iterations = next(&mut i, arg)?.parse()?,
            "--flop-runouts" => cfg.flop_runouts = next(&mut i, arg)?.parse()?,
            "--river-max-combos" => cfg.river_max_combos = next(&mut i, arg)?.parse()?,
            "--postflop-max-combos" => cfg.postflop_max_combos = next(&mut i, arg)?.parse()?,
            "--equity-samples" => cfg.equity_samples = next(&mut i, arg)?.parse()?,
            "--aivat-mc-samples" => cfg.aivat_mc_samples = next(&mut i, arg)?.parse()?,
            "--sampling-mode" => {
                let v = next(&mut i, arg)?;
                if v != "mixed" && v != "argmax" {
                    bail!("--sampling-mode must be 'mixed' or 'argmax'");
                }
                cfg.sampling_mode = v;
            }
            "--rake-pct" => cfg.rake_pct = next(&mut i, arg)?.parse()?,
            "--rake-cap-bb" => cfg.rake_cap_bb = next(&mut i, arg)?.parse()?,
            "--db-mode" => {
                let v = next(&mut i, arg)?;
                if v != "memory" && v != "temp-file" {
                    bail!("--db-mode must be 'memory' or 'temp-file'");
                }
                cfg.db_mode = v;
            }
            "--threads" => cfg.threads = next(&mut i, arg)?.parse()?,
            "--json-out" => cfg.json_out = PathBuf::from(next(&mut i, arg)?),
            "--md-out" => cfg.md_out = PathBuf::from(next(&mut i, arg)?),
            other => bail!("Unknown argument: {other} (use --help)"),
        }
        i += 1;
    }

    if cfg.deals_per_seed == 0 {
        bail!("--deals-per-seed must be >= 1");
    }
    if cfg.seeds == 0 {
        bail!("--seeds must be >= 1");
    }
    if cfg.opponents.is_empty() {
        bail!("--opponents cannot be empty");
    }
    if cfg.arms.is_empty() {
        bail!("--arms cannot be empty");
    }
    Ok(cfg)
}

fn build_router(cfg: &CliConfig, seed: u64) -> HybridDecisionRouter {
    HybridDecisionRouter::with_config(
        RiverSolverConfig {
            iterations: cfg.river_iterations,
            time_budget_ms: cfg.solver_time_budget_ms,
            max_combos_per_side: cfg.river_max_combos,
            ..Default::default()
        },
        PostflopDepthLimitedConfig {
            flop_iterations: cfg.flop_iterations,
            turn_iterations: cfg.turn_iterations,
            flop_runouts: cfg.flop_runouts,
            max_combos_per_side: cfg.postflop_max_combos,
            time_budget_ms: cfg.solver_time_budget_ms,
            ..Default::default()
        },
        &cfg.sampling_mode,
        seed,
        cfg.equity_samples,
    )
}

fn build_villain(cfg: &CliConfig, opponent: &str, seed: u64) -> Result<Box<dyn PokerAgent>> {
    let villain_seed = seed.wrapping_add(100);
    if opponent == "self_play" {
        let gto_villain: Arc<dyn Decider> = Arc::new(build_router(cfg, villain_seed));
        Ok(Box::new(RouterAgent::new(gto_villain, "Poketext_GTO_Villain")))
    } else {
        let kind = if opponent == "tilt" { "tilt_drift" } else { opponent };
        make_opponent(kind, villain_seed).map_err(|e| anyhow!("{e}"))
    }
}

struct SeedRunOutput {
    seed_idx: usize,
    seed: u64,
    hero_name: String,
    villain_name: String,
    outcomes: Vec<HandOutcome>,
    seed_summary: SeedSummary,
    avg_river_exploit: Option<f64>,
    river_exploit_weight: u64,
    villain_profile: Option<Value>,
}

fn open_temp_db(cfg: &CliConfig, opponent: &str, seed: u64) -> Result<(Arc<PoketextDb>, Option<PathBuf>)> {
    if cfg.db_mode == "temp-file" {
        let pid = std::process::id();
        let path = env::temp_dir().join(format!("poketext_bench_{pid}_{opponent}_{seed}.sqlite"));
        let _ = fs::remove_file(&path);
        let db = Arc::new(PoketextDb::open(&path).map_err(|e| anyhow!("{e}"))?);
        Ok((db, Some(path)))
    } else {
        let db = Arc::new(PoketextDb::open_memory().map_err(|e| anyhow!("{e}"))?);
        Ok((db, None))
    }
}

fn cleanup_temp_db(path: Option<PathBuf>) {
    if let Some(p) = path {
        let _ = fs::remove_file(&p);
        let wal = PathBuf::from(format!("{}-wal", p.display()));
        let shm = PathBuf::from(format!("{}-shm", p.display()));
        let _ = fs::remove_file(wal);
        let _ = fs::remove_file(shm);
    }
}

fn run_single_seed(
    cfg: &CliConfig,
    opponent: &str,
    arm: &str,
    seed_idx: usize,
    seed: u64,
) -> Result<SeedRunOutput> {
    let t0 = Instant::now();
    let match_cfg = MatchConfig {
        num_deals: cfg.deals_per_seed,
        duplicate: true,
        rake_pct: cfg.rake_pct,
        rake_cap_bb: cfg.rake_cap_bb,
        seed,
        aivat_mc_samples: cfg.aivat_mc_samples,
        table_id: format!("bench_{arm}_{opponent}_{seed}"),
        ..Default::default()
    };

    let mut villain = build_villain(cfg, opponent, seed)?;
    let villain_name = villain.name();

    let (hero_name, router_arc, store_opt, model_opt, temp_path) = if arm == "rnr" {
        let (db, temp_path) = open_temp_db(cfg, opponent, seed)?;
        let model = Arc::new(OpponentModeler::new(db.clone()));
        let mut r = build_router(cfg, seed);
        r.opponent_modeler = Some(model.clone() as Arc<dyn OpponentModel>);
        r.enable_rnr = true;
        let router = Arc::new(r);
        let store: Arc<dyn HandStore> = db;
        (
            "Poketext_Adaptive_RNR".to_string(),
            router,
            Some(store),
            Some(model),
            temp_path,
        )
    } else {
        let router = Arc::new(build_router(cfg, seed));
        (
            if opponent == "self_play" {
                "Poketext_GTO_Hero".to_string()
            } else {
                "Poketext_GTO_Pure".to_string()
            },
            router,
            None,
            None,
            None,
        )
    };

    let decider: Arc<dyn Decider> = router_arc.clone();
    let mut hero = RouterAgent::new(decider, hero_name.clone());

    let run_res = run_duplicate_match(&mut hero, villain.as_mut(), &match_cfg, store_opt);
    let elapsed_secs = t0.elapsed().as_secs_f64();

    let (summary, mut outcomes) = match run_res {
        Ok(v) => v,
        Err(e) => {
            cleanup_temp_db(temp_path);
            return Err(anyhow!("seed {seed} ({opponent}/{arm}) failed: {e}"));
        }
    };

    let metrics = router_arc.metrics();
    let router_requests = metrics
        .get("total_requests")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let rnr_activations = metrics
        .get("rnr_activations")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let avg_river_exploit = metrics
        .get("avg_river_exploitability_pct_pot")
        .and_then(Value::as_f64);
    let postflop_solves = metrics
        .get("tier_counts")
        .and_then(Value::as_object)
        .map(|m| {
            m.get("dcfr_river_solver").and_then(Value::as_u64).unwrap_or(0)
                + m.get("dcfr_turn_solver").and_then(Value::as_u64).unwrap_or(0)
                + m.get("dcfr_flop_solver").and_then(Value::as_u64).unwrap_or(0)
        })
        .unwrap_or(0);

    let villain_profile = model_opt.as_ref().map(|m| m.get_profile(&villain_name));
    let dominant_archetype = villain_profile
        .as_ref()
        .and_then(|p| p.get("dominant_archetype"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let drift_alert = villain_profile
        .as_ref()
        .and_then(|p| p.get("drift_alert"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());

    drop(model_opt);
    cleanup_temp_db(temp_path);

    // Offset deal_id globally across seeds so summarize_match pairs duplicate deals cleanly!
    let deal_offset = (seed_idx as i64) * (cfg.deals_per_seed as i64);
    for o in &mut outcomes {
        o.deal_id += deal_offset;
        o.hand_id = format!("s{seed}_{}", o.hand_id);
    }

    let seed_summary = SeedSummary {
        seed,
        hands: summary.hands,
        duplicate_pairs: summary.duplicate_pairs,
        raw_bb100: round3(summary.raw.bb_per_100),
        dup_bb100: summary.duplicate_paired.map(|m| round3(m.bb_per_100)),
        aivat_bb100: round3(summary.aivat.bb_per_100),
        aivat_dup_bb100: summary.aivat_duplicate_paired.map(|m| round3(m.bb_per_100)),
        rnr_activations,
        router_requests,
        elapsed_secs: round3(elapsed_secs),
        dominant_archetype,
        drift_alert,
    };

    Ok(SeedRunOutput {
        seed_idx,
        seed,
        hero_name,
        villain_name,
        outcomes,
        seed_summary,
        avg_river_exploit,
        river_exploit_weight: postflop_solves,
        villain_profile,
    })
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn round4(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

type PairOutcomes = BTreeMap<i64, (f64, f64)>;

fn pair_map(outcomes: &[HandOutcome]) -> PairOutcomes {
    let mut grouped: BTreeMap<i64, Vec<&HandOutcome>> = BTreeMap::new();
    for o in outcomes {
        grouped.entry(o.deal_id).or_default().push(o);
    }
    let mut out = BTreeMap::new();
    for (deal_id, pair) in grouped {
        if pair.len() == 2 {
            let (a, b) = (pair[0].seat_assignment, pair[1].seat_assignment);
            if (a == 0 && b == 1) || (a == 1 && b == 0) {
                let raw_avg = 0.5 * (pair[0].hero_net_bb + pair[1].hero_net_bb);
                let aivat_avg = 0.5 * (pair[0].aivat_net_bb() + pair[1].aivat_net_bb());
                out.insert(deal_id, (raw_avg, aivat_avg));
            }
        }
    }
    out
}

fn compute_paired_delta(
    opponent: &str,
    gto_pairs: &PairOutcomes,
    rnr_pairs: &PairOutcomes,
) -> Option<PairedDelta> {
    let mut dup_diffs = Vec::new();
    let mut aivat_diffs = Vec::new();
    for (deal_id, &(g_raw, g_aivat)) in gto_pairs {
        if let Some(&(r_raw, r_aivat)) = rnr_pairs.get(deal_id) {
            dup_diffs.push(r_raw - g_raw);
            aivat_diffs.push(r_aivat - g_aivat);
        }
    }
    if dup_diffs.is_empty() {
        return None;
    }
    let dup_est = estimate_from_paired_deals(&dup_diffs);
    let aivat_est = estimate_from_paired_deals(&aivat_diffs);
    Some(PairedDelta {
        opponent: opponent.to_string(),
        pairs: dup_diffs.len(),
        dup_delta_bb100: round3(dup_est.bb_per_100),
        dup_ci95_low: round3(dup_est.ci95_low),
        dup_ci95_high: round3(dup_est.ci95_high),
        aivat_dup_delta_bb100: round3(aivat_est.bb_per_100),
        aivat_dup_ci95_low: round3(aivat_est.ci95_low),
        aivat_dup_ci95_high: round3(aivat_est.ci95_high),
    })
}

fn summarize_villain_models(profiles: &[Value]) -> Option<VillainModelSummary> {
    if profiles.is_empty() {
        return None;
    }
    let mut archetype_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut drift_alert_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut conf_sum = 0.0;
    let mut hud_sums: BTreeMap<String, f64> = BTreeMap::new();
    let mut hud_counts: BTreeMap<String, usize> = BTreeMap::new();

    for p in profiles {
        if let Some(a) = p.get("dominant_archetype").and_then(Value::as_str) {
            *archetype_counts.entry(a.to_string()).or_default() += 1;
        }
        if let Some(d) = p.get("drift_alert").and_then(Value::as_str) {
            *drift_alert_counts.entry(d.to_string()).or_default() += 1;
        }
        conf_sum += p
            .get("archetype_confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        if let Some(hud) = p.get("hud_stats").and_then(Value::as_object) {
            for (k, v) in hud {
                if let Some(x) = v.as_f64() {
                    *hud_sums.entry(k.clone()).or_default() += x;
                    *hud_counts.entry(k.clone()).or_default() += 1;
                }
            }
        }
    }

    let mean_hud_stats = hud_sums
        .into_iter()
        .map(|(k, s)| {
            let c = hud_counts.get(&k).copied().unwrap_or(1) as f64;
            (k, round4(s / c))
        })
        .collect();

    Some(VillainModelSummary {
        archetype_counts,
        drift_alert_counts,
        mean_archetype_confidence: round4(conf_sum / profiles.len() as f64),
        mean_hud_stats,
    })
}

fn run_matchup(
    cfg: &CliConfig,
    opponent: &str,
    arm: &str,
    campaign_start: Instant,
    stopped_flag: &AtomicBool,
) -> Result<Option<(MatchupResult, PairOutcomes)>> {
    if cfg.time_budget_secs > 0 && campaign_start.elapsed().as_secs() >= cfg.time_budget_secs {
        stopped_flag.store(true, Ordering::Relaxed);
        return Ok(None);
    }

    let t0 = Instant::now();
    let seed_jobs: Vec<(usize, u64)> = (0..cfg.seeds)
        .map(|idx| (idx, cfg.seed_base + (idx as u64) * cfg.seed_stride))
        .collect();

    let seed_results: Vec<Result<Option<SeedRunOutput>>> = seed_jobs
        .into_par_iter()
        .map(|(idx, seed)| {
            if cfg.time_budget_secs > 0
                && campaign_start.elapsed().as_secs() >= cfg.time_budget_secs
            {
                stopped_flag.store(true, Ordering::Relaxed);
                return Ok(None);
            }
            run_single_seed(cfg, opponent, arm, idx, seed).map(Some)
        })
        .collect();

    let mut completed: Vec<SeedRunOutput> = Vec::new();
    for res in seed_results {
        if let Some(s) = res? {
            completed.push(s);
        }
    }
    if completed.is_empty() {
        return Ok(None);
    }
    completed.sort_by_key(|s| s.seed_idx);

    let elapsed_secs = t0.elapsed().as_secs_f64();
    let hero_name = completed[0].hero_name.clone();
    let villain_name = completed[0].villain_name.clone();

    let mut all_outcomes: Vec<HandOutcome> =
        Vec::with_capacity(completed.len() * cfg.deals_per_seed * 2);
    let mut seeds_done = Vec::with_capacity(completed.len());
    let mut per_seed = Vec::with_capacity(completed.len());
    let mut total_requests: u64 = 0;
    let mut total_rnr_activations: u64 = 0;
    let mut exploit_weighted_sum = 0.0;
    let mut exploit_weight_total: u64 = 0;
    let mut villain_profiles: Vec<Value> = Vec::new();

    for s in completed {
        seeds_done.push(s.seed);
        total_requests += s.seed_summary.router_requests;
        total_rnr_activations += s.seed_summary.rnr_activations;
        if let Some(ex) = s.avg_river_exploit {
            let w = s.river_exploit_weight.max(1);
            exploit_weighted_sum += ex * w as f64;
            exploit_weight_total += w;
        }
        if let Some(p) = s.villain_profile {
            villain_profiles.push(p);
        }
        per_seed.push(s.seed_summary);
        all_outcomes.extend(s.outcomes);
    }

    let summary = summarize_match(&all_outcomes, &hero_name, &villain_name);
    let pairs = pair_map(&all_outcomes);

    let vr_aivat_dup = summary.aivat_duplicate_paired.and_then(|ad| {
        if ad.std_bb_per_100 > 1e-9 {
            Some(round3(
                summary.raw.std_bb_per_100.powi(2) / ad.std_bb_per_100.powi(2),
            ))
        } else {
            None
        }
    });

    let mut btn_sum = 0.0;
    let mut btn_n = 0usize;
    let mut bb_sum = 0.0;
    let mut bb_n = 0usize;
    let mut showdowns = 0usize;
    let mut street_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut all_lat: Vec<f64> = Vec::new();

    for o in &all_outcomes {
        if o.seat_assignment == 0 {
            btn_sum += o.hero_net_bb;
            btn_n += 1;
        } else {
            bb_sum += o.hero_net_bb;
            bb_n += 1;
        }
        if o.went_to_showdown {
            showdowns += 1;
        }
        *street_counts.entry(o.final_street.clone()).or_default() += 1;
        all_lat.extend_from_slice(&o.hero_latencies_ms);
    }

    all_lat.sort_by(f64::total_cmp);
    let n_lat = all_lat.len();
    let lat_mean = if n_lat > 0 {
        all_lat.iter().sum::<f64>() / n_lat as f64
    } else {
        0.0
    };
    let lat_p99 = if n_lat > 0 {
        all_lat[(n_lat - 1).min((0.99 * n_lat as f64) as usize)]
    } else {
        0.0
    };

    let btn_bb100 = if btn_n > 0 {
        100.0 * btn_sum / btn_n as f64
    } else {
        0.0
    };
    let bb_bb100 = if bb_n > 0 {
        100.0 * bb_sum / bb_n as f64
    } else {
        0.0
    };

    let result = MatchupResult {
        opponent: opponent.to_string(),
        arm: arm.to_string(),
        hero_name,
        villain_name,
        seeds: seeds_done,
        deals_per_seed: cfg.deals_per_seed,
        hands: summary.hands,
        duplicate_pairs: summary.duplicate_pairs,
        elapsed_secs: round3(elapsed_secs),
        hands_per_sec: round3(summary.hands as f64 / elapsed_secs.max(1e-6)),
        summary: summary.to_value(),
        variance_reduction_aivat_dup_vs_raw: vr_aivat_dup,
        btn_bb_per_100: round3(btn_bb100),
        bb_bb_per_100: round3(bb_bb100),
        showdown_rate: round4(showdowns as f64 / summary.hands.max(1) as f64),
        final_street_counts: street_counts,
        total_hero_decisions: n_lat,
        latency_mean_ms: round3(lat_mean),
        latency_p50_ms: round3(summary.latency_p50_ms),
        latency_p95_ms: round3(summary.latency_p95_ms),
        latency_p99_ms: round3(lat_p99),
        router_requests: total_requests,
        rnr_activations: total_rnr_activations,
        rnr_activation_rate: if total_requests > 0 {
            round4(total_rnr_activations as f64 / total_requests as f64)
        } else {
            0.0
        },
        avg_river_exploitability_pct_pot: if exploit_weight_total > 0 {
            Some(round4(exploit_weighted_sum / exploit_weight_total as f64))
        } else {
            None
        },
        villain_model: summarize_villain_models(&villain_profiles),
        per_seed,
    };

    Ok(Some((result, pairs)))
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory {}", parent.display()))?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let cfg = parse_args()?;
    if cfg.threads > 0 {
        rayon::ThreadPoolBuilder::new()
            .num_threads(cfg.threads)
            .build_global()
            .context("Failed to initialize rayon thread pool")?;
    }
    let rayon_threads = rayon::current_num_threads();

    eprintln!(
        "[poketext-bench] Starting Track C campaign: opponents={:?} arms={:?} deals/seed={} seeds={} ({} hands/arm) threads={} rake={:.1}%/{:.1}bb",
        cfg.opponents,
        cfg.arms,
        cfg.deals_per_seed,
        cfg.seeds,
        cfg.deals_per_seed * 2 * cfg.seeds,
        rayon_threads,
        cfg.rake_pct * 100.0,
        cfg.rake_cap_bb,
    );

    let campaign_start = Instant::now();
    let stopped_flag = AtomicBool::new(false);
    let mut results: Vec<MatchupResult> = Vec::new();
    let mut pair_store: BTreeMap<(String, String), BTreeMap<i64, (f64, f64)>> = BTreeMap::new();

    for opponent in &cfg.opponents {
        let arms_for_opp: Vec<String> = if opponent == "self_play" {
            let mut v = Vec::new();
            if cfg.arms.iter().any(|a| a == "gto") {
                v.push("gto".to_string());
            }
            if cfg.self_play_rnr && cfg.arms.iter().any(|a| a == "rnr") {
                v.push("rnr".to_string());
            }
            v
        } else {
            cfg.arms.clone()
        };

        for arm in arms_for_opp {
            eprintln!("[poketext-bench] Running {opponent} / {arm} ...");
            match run_matchup(&cfg, opponent, &arm, campaign_start, &stopped_flag)? {
                Some((res, pairs)) => {
                    let aivat_dup = res
                        .summary
                        .get("aivat_duplicate_paired")
                        .and_then(|v| v.get("bb_per_100"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let dup = res
                        .summary
                        .get("duplicate_paired")
                        .and_then(|v| v.get("bb_per_100"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    eprintln!(
                        "  -> done {} hands in {:.1}s ({:.1} h/s): dup={:+.2}, aivat+dup={:+.2} bb/100, lat p50/p95={:.2}/{:.2}ms, rnr_act={}",
                        res.hands,
                        res.elapsed_secs,
                        res.hands_per_sec,
                        dup,
                        aivat_dup,
                        res.latency_p50_ms,
                        res.latency_p95_ms,
                        res.rnr_activations
                    );
                    pair_store.insert((opponent.clone(), arm.clone()), pairs);
                    results.push(res);
                }
                None => {
                    eprintln!("  -> skipped {opponent} / {arm} (time budget reached)");
                }
            }
        }
    }

    let mut deltas = Vec::new();
    for opponent in &cfg.opponents {
        if let (Some(gto_p), Some(rnr_p)) = (
            pair_store.get(&(opponent.clone(), "gto".into())),
            pair_store.get(&(opponent.clone(), "rnr".into())),
        ) {
            if let Some(d) = compute_paired_delta(opponent, gto_p, rnr_p) {
                deltas.push(d);
            }
        }
    }

    let anomalies = detect_anomalies(&results, &deltas, cfg.solver_time_budget_ms);
    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let report = BenchmarkReport {
        generated_at_unix: round3(now_unix),
        total_elapsed_secs: round3(campaign_start.elapsed().as_secs_f64()),
        stopped_early_by_time_budget: stopped_flag.load(Ordering::Relaxed),
        config: BenchConfigJson {
            command: cfg.raw_command.clone(),
            deals_per_seed: cfg.deals_per_seed,
            seeds_requested: cfg.seeds,
            seed_base: cfg.seed_base,
            seed_stride: cfg.seed_stride,
            opponents: cfg.opponents.clone(),
            arms: cfg.arms.clone(),
            self_play_rnr: cfg.self_play_rnr,
            rake_pct: cfg.rake_pct,
            rake_cap_bb: cfg.rake_cap_bb,
            time_budget_secs: cfg.time_budget_secs,
            solver_time_budget_ms: cfg.solver_time_budget_ms,
            river_iterations: cfg.river_iterations,
            turn_iterations: cfg.turn_iterations,
            flop_iterations: cfg.flop_iterations,
            flop_runouts: cfg.flop_runouts,
            river_max_combos: cfg.river_max_combos,
            postflop_max_combos: cfg.postflop_max_combos,
            equity_samples: cfg.equity_samples,
            aivat_mc_samples: cfg.aivat_mc_samples,
            sampling_mode: cfg.sampling_mode.clone(),
            db_mode: cfg.db_mode.clone(),
            rayon_threads,
        },
        results,
        rnr_vs_gto_deltas: deltas,
        anomalies,
    };

    ensure_parent(&cfg.json_out)?;
    let json_text = serde_json::to_string_pretty(&report)?;
    fs::write(&cfg.json_out, json_text)
        .with_context(|| format!("Failed to write {}", cfg.json_out.display()))?;

    ensure_parent(&cfg.md_out)?;
    let md_text = render_markdown(&report);
    fs::write(&cfg.md_out, md_text)
        .with_context(|| format!("Failed to write {}", cfg.md_out.display()))?;

    eprintln!(
        "[poketext-bench] Finished in {:.1}s. Wrote {} and {}. Anomalies flagged: {}",
        report.total_elapsed_secs,
        cfg.json_out.display(),
        cfg.md_out.display(),
        report.anomalies.len()
    );
    Ok(())
}
