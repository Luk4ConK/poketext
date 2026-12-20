use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchConfigJson {
    pub command: String,
    pub deals_per_seed: usize,
    pub seeds_requested: usize,
    pub seed_base: u64,
    pub seed_stride: u64,
    pub opponents: Vec<String>,
    pub arms: Vec<String>,
    pub self_play_rnr: bool,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub time_budget_secs: u64,
    pub solver_time_budget_ms: u64,
    pub river_iterations: usize,
    pub turn_iterations: usize,
    pub flop_iterations: usize,
    pub flop_runouts: usize,
    pub river_max_combos: usize,
    pub postflop_max_combos: usize,
    pub equity_samples: usize,
    pub aivat_mc_samples: usize,
    pub sampling_mode: String,
    pub db_mode: String,
    pub rayon_threads: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedSummary {
    pub seed: u64,
    pub hands: usize,
    pub duplicate_pairs: usize,
    pub raw_bb100: f64,
    pub dup_bb100: Option<f64>,
    pub aivat_bb100: f64,
    pub aivat_dup_bb100: Option<f64>,
    pub rnr_activations: u64,
    pub router_requests: u64,
    pub elapsed_secs: f64,
    pub dominant_archetype: Option<String>,
    pub drift_alert: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VillainModelSummary {
    pub archetype_counts: BTreeMap<String, usize>,
    pub drift_alert_counts: BTreeMap<String, usize>,
    pub mean_archetype_confidence: f64,
    pub mean_hud_stats: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchupResult {
    pub opponent: String,
    pub arm: String,
    pub hero_name: String,
    pub villain_name: String,
    pub seeds: Vec<u64>,
    pub deals_per_seed: usize,
    pub hands: usize,
    pub duplicate_pairs: usize,
    pub elapsed_secs: f64,
    pub hands_per_sec: f64,
    pub summary: Value,
    pub variance_reduction_aivat_dup_vs_raw: Option<f64>,
    pub btn_bb_per_100: f64,
    pub bb_bb_per_100: f64,
    pub showdown_rate: f64,
    pub final_street_counts: BTreeMap<String, usize>,
    pub total_hero_decisions: usize,
    pub latency_mean_ms: f64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub router_requests: u64,
    pub rnr_activations: u64,
    pub rnr_activation_rate: f64,
    pub avg_river_exploitability_pct_pot: Option<f64>,
    pub villain_model: Option<VillainModelSummary>,
    pub per_seed: Vec<SeedSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDelta {
    pub opponent: String,
    pub pairs: usize,
    pub dup_delta_bb100: f64,
    pub dup_ci95_low: f64,
    pub dup_ci95_high: f64,
    pub aivat_dup_delta_bb100: f64,
    pub aivat_dup_ci95_low: f64,
    pub aivat_dup_ci95_high: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Anomaly {
    pub severity: String,
    pub opponent: String,
    pub arm: String,
    pub check: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub generated_at_unix: f64,
    pub total_elapsed_secs: f64,
    pub stopped_early_by_time_budget: bool,
    pub config: BenchConfigJson,
    pub results: Vec<MatchupResult>,
    pub rnr_vs_gto_deltas: Vec<PairedDelta>,
    pub anomalies: Vec<Anomaly>,
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn get_est(summary: &Value, key: &str) -> Option<(f64, f64, f64)> {
    let obj = summary.get(key)?.as_object()?;
    Some((
        obj.get("bb_per_100")?.as_f64()?,
        obj.get("ci95_low")?.as_f64()?,
        obj.get("ci95_high")?.as_f64()?,
    ))
}

pub fn detect_anomalies(
    results: &[MatchupResult],
    deltas: &[PairedDelta],
    solver_time_budget_ms: u64,
) -> Vec<Anomaly> {
    let mut out = Vec::new();

    for r in results {
        let primary = get_est(&r.summary, "aivat_duplicate_paired")
            .or_else(|| get_est(&r.summary, "duplicate_paired"))
            .or_else(|| get_est(&r.summary, "aivat"))
            .or_else(|| get_est(&r.summary, "raw"));
        let dup = get_est(&r.summary, "duplicate_paired");
        let aivat = get_est(&r.summary, "aivat");
        let raw = get_est(&r.summary, "raw");

        if r.opponent == "self_play" && r.arm == "gto" {
            if let Some((mean, lo, hi)) = primary {
                if lo > 0.0 || hi < 0.0 {
                    out.push(Anomaly {
                        severity: "HIGH".into(),
                        opponent: r.opponent.clone(),
                        arm: r.arm.clone(),
                        check: "self_play_zero_ev".into(),
                        detail: format!(
                            "GTO self-play AIVAT+dup is {mean:+.2} bb/100 (95% CI [{lo:+.2}, {hi:+.2}]), excluding 0.0 — indicates seat/symmetry bias or RNG correlation."
                        ),
                    });
                }
            }
            if let Some((mean, lo, hi)) = dup {
                if lo > 0.0 || hi < 0.0 {
                    out.push(Anomaly {
                        severity: "HIGH".into(),
                        opponent: r.opponent.clone(),
                        arm: r.arm.clone(),
                        check: "self_play_dup_zero_ev".into(),
                        detail: format!(
                            "GTO self-play duplicate-paired is {mean:+.2} bb/100 (95% CI [{lo:+.2}, {hi:+.2}]), excluding 0.0."
                        ),
                    });
                }
            }
        }

        if matches!(r.opponent.as_str(), "calling_station" | "nit" | "random") {
            if let Some((mean, lo, hi)) = primary {
                if hi < 0.0 {
                    out.push(Anomaly {
                        severity: "HIGH".into(),
                        opponent: r.opponent.clone(),
                        arm: r.arm.clone(),
                        check: "must_beat_weak_baseline".into(),
                        detail: format!(
                            "{} arm LOSES to {} at {mean:+.2} bb/100 (AIVAT+dup 95% CI [{lo:+.2}, {hi:+.2}]).",
                            r.arm.to_uppercase(),
                            r.opponent
                        ),
                    });
                } else if lo <= 0.0 {
                    out.push(Anomaly {
                        severity: "MEDIUM".into(),
                        opponent: r.opponent.clone(),
                        arm: r.arm.clone(),
                        check: "must_beat_weak_baseline".into(),
                        detail: format!(
                            "{} arm does not significantly beat {} ({mean:+.2} bb/100, AIVAT+dup 95% CI [{lo:+.2}, {hi:+.2}]).",
                            r.arm.to_uppercase(),
                            r.opponent
                        ),
                    });
                }
            }
        } else if matches!(r.opponent.as_str(), "tag" | "lag" | "tilt") {
            if let Some((mean, lo, hi)) = primary {
                if hi < 0.0 {
                    out.push(Anomaly {
                        severity: "HIGH".into(),
                        opponent: r.opponent.clone(),
                        arm: r.arm.clone(),
                        check: "losing_to_heuristic_baseline".into(),
                        detail: format!(
                            "{} arm LOSES to heuristic baseline {} at {mean:+.2} bb/100 (AIVAT+dup 95% CI [{lo:+.2}, {hi:+.2}]).",
                            r.arm.to_uppercase(),
                            r.opponent
                        ),
                    });
                }
            }
        }

        // Check if raw/dup/aivat point estimates disagree starkly with AIVAT+dup (potential AIVAT control variate bias!)
        if let (Some((d_mean, d_lo, d_hi)), Some((a_mean, a_lo, a_hi))) = (dup, primary) {
            if (d_mean - a_mean).abs() > 15.0 && (d_hi < a_lo || a_hi < d_lo) {
                out.push(Anomaly {
                    severity: "MEDIUM".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "aivat_vs_duplicate_divergence".into(),
                    detail: format!(
                        "Duplicate-paired ({d_mean:+.2}, CI [{d_lo:+.2}, {d_hi:+.2}]) and AIVAT+dup ({a_mean:+.2}, CI [{a_lo:+.2}, {a_hi:+.2}]) have non-overlapping CIs — inspect AIVAT control variate zero-mean assumption."
                    ),
                });
            }
        }
        if let (Some((r_mean, r_lo, r_hi)), Some((a_mean, a_lo, a_hi))) = (raw, aivat) {
            if (r_mean - a_mean).abs() > 25.0 && (r_hi < a_lo || a_hi < r_lo) {
                out.push(Anomaly {
                    severity: "MEDIUM".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "aivat_vs_raw_divergence".into(),
                    detail: format!(
                        "Raw ({r_mean:+.2}, CI [{r_lo:+.2}, {r_hi:+.2}]) and AIVAT ({a_mean:+.2}, CI [{a_lo:+.2}, {a_hi:+.2}]) have non-overlapping CIs."
                    ),
                });
            }
        }

        // Variance reduction checks
        let vr_aivat = r
            .summary
            .get("variance_reduction_aivat_vs_raw")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        if vr_aivat < 1.0 {
            out.push(Anomaly {
                severity: "LOW".into(),
                opponent: r.opponent.clone(),
                arm: r.arm.clone(),
                check: "aivat_variance_increase".into(),
                detail: format!(
                    "AIVAT variance reduction vs raw is {vr_aivat:.3}x (< 1.0x), meaning the control variate added variance instead of reducing it."
                ),
            });
        }
        if let Some(vr_dup) = r
            .summary
            .get("variance_reduction_dup_vs_raw")
            .and_then(Value::as_f64)
        {
            if vr_dup < 1.0 {
                out.push(Anomaly {
                    severity: "LOW".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "duplicate_variance_increase".into(),
                    detail: format!(
                        "Duplicate-pairing variance reduction vs raw is {vr_dup:.3}x (< 1.0x)."
                    ),
                });
            }
        }

        // RNR activation sanity
        if r.arm == "rnr" && r.opponent != "self_play" && r.rnr_activations == 0 {
            out.push(Anomaly {
                severity: "MEDIUM".into(),
                opponent: r.opponent.clone(),
                arm: r.arm.clone(),
                check: "rnr_never_activated".into(),
                detail: format!(
                    "Adaptive RNR had 0 activations across {} router decisions against {}.",
                    r.router_requests, r.opponent
                ),
            });
        }
        if r.arm == "rnr" && r.opponent == "self_play" && r.rnr_activation_rate > 0.05 {
            out.push(Anomaly {
                severity: "MEDIUM".into(),
                opponent: r.opponent.clone(),
                arm: r.arm.clone(),
                check: "rnr_false_positive_self_play".into(),
                detail: format!(
                    "Adaptive RNR activated on {:.1}% of decisions ({} / {}) against a stationary GTO self-play opponent (expected near 0%; likely HU vs 6-max GTO_Reg prior mismatch in poketext-storage).",
                    r.rnr_activation_rate * 100.0,
                    r.rnr_activations,
                    r.router_requests
                ),
            });
        }

        // Stationary drift-alert false-positive & archetype classification checks
        if let Some(vm) = &r.villain_model {
            let total_drifts: usize = vm.drift_alert_counts.values().sum();
            let n_seeds = r.seeds.len();
            if r.opponent != "tilt" && total_drifts > 0 && n_seeds >= 4 && total_drifts * 4 >= n_seeds {
                out.push(Anomaly {
                    severity: "MEDIUM".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "drift_alert_false_positive_stationary".into(),
                    detail: format!(
                        "OpponentModeler fired drift_alert in {total_drifts}/{n_seeds} seeds ({:?}) against stationary opponent `{}` (likely caused by cumulative non-resetting `big_pots_lost >= 1` lowering EWMA drift thresholds in poketext-storage/src/opponent.rs).",
                        vm.drift_alert_counts, r.opponent
                    ),
                });
            }
            if r.opponent == "nit" && vm.archetype_counts.get("Nit").copied().unwrap_or(0) == 0 {
                out.push(Anomaly {
                    severity: "MEDIUM".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "archetype_misclassification".into(),
                    detail: format!(
                        "Nit_Baseline was never classified as `Nit` across {n_seeds} seeds (classified as {:?}, mean conf {:.2}; HUD VPIP={:.1}%, fold_to_3bet={:.1}%, fold_to_flop_cbet={:.1}%).",
                        vm.archetype_counts,
                        vm.mean_archetype_confidence,
                        vm.mean_hud_stats.get("vpip").copied().unwrap_or(0.0) * 100.0,
                        vm.mean_hud_stats.get("fold_to_3bet").copied().unwrap_or(0.0) * 100.0,
                        vm.mean_hud_stats.get("fold_to_flop_cbet").copied().unwrap_or(0.0) * 100.0,
                    ),
                });
            }
            if r.opponent == "tag" && vm.archetype_counts.get("TAG").copied().unwrap_or(0) == 0 {
                out.push(Anomaly {
                    severity: "LOW".into(),
                    opponent: r.opponent.clone(),
                    arm: r.arm.clone(),
                    check: "archetype_misclassification".into(),
                    detail: format!(
                        "TAG_Baseline was never classified as `TAG` across {n_seeds} seeds (classified as {:?}, mean conf {:.2}; HUD VPIP={:.1}%, PFR={:.1}%, fold_to_flop_cbet={:.1}% — baseline plays much looser/more passively than 6-max TAG).",
                        vm.archetype_counts,
                        vm.mean_archetype_confidence,
                        vm.mean_hud_stats.get("vpip").copied().unwrap_or(0.0) * 100.0,
                        vm.mean_hud_stats.get("pfr").copied().unwrap_or(0.0) * 100.0,
                        vm.mean_hud_stats.get("fold_to_flop_cbet").copied().unwrap_or(0.0) * 100.0,
                    ),
                });
            }
        }

        // Positional inversion check vs Nit/TAG (in HU NLHE, BTN IP should generally outperform BB OOP vs tight/balanced villains)
        if matches!(r.opponent.as_str(), "nit" | "tag") && r.bb_bb_per_100 - r.btn_bb_per_100 > 15.0 {
            out.push(Anomaly {
                severity: "LOW".into(),
                opponent: r.opponent.clone(),
                arm: r.arm.clone(),
                check: "positional_inversion_btn_vs_bb".into(),
                detail: format!(
                    "{} arm vs `{}` wins significantly less on BTN ({:+.1} bb/100) than in BB ({:+.1} bb/100), suggesting overly tight HU BTN opening/stealing or under-exploiting villain's BB folds.",
                    r.arm.to_uppercase(),
                    r.opponent,
                    r.btn_bb_per_100,
                    r.bb_bb_per_100
                ),
            });
        }

        // Latency sanity
        if r.latency_p95_ms > solver_time_budget_ms as f64 * 1.5 {
            out.push(Anomaly {
                severity: "LOW".into(),
                opponent: r.opponent.clone(),
                arm: r.arm.clone(),
                check: "latency_exceeds_budget".into(),
                detail: format!(
                    "Decision latency p95 = {:.2} ms exceeds 1.5x solver budget ({solver_time_budget_ms} ms).",
                    r.latency_p95_ms
                ),
            });
        }
    }

    for d in deltas {
        if d.aivat_dup_ci95_high < 0.0 && d.dup_ci95_high < 0.0 {
            out.push(Anomaly {
                severity: "MEDIUM".into(),
                opponent: d.opponent.clone(),
                arm: "rnr_vs_gto".into(),
                check: "rnr_underperforms_gto".into(),
                detail: format!(
                    "Adaptive RNR significantly underperforms pure GTO vs {}: paired delta = {:+.2} bb/100 (dup 95% CI [{:+.2}, {:+.2}]), AIVAT+dup delta = {:+.2} bb/100 (95% CI [{:+.2}, {:+.2}]).",
                    d.opponent,
                    d.dup_delta_bb100,
                    d.dup_ci95_low,
                    d.dup_ci95_high,
                    d.aivat_dup_delta_bb100,
                    d.aivat_dup_ci95_low,
                    d.aivat_dup_ci95_high
                ),
            });
        }
    }

    out
}

fn fmt_ci(summary: &Value, key: &str) -> String {
    match get_est(summary, key) {
        Some((m, lo, hi)) => format!("{m:+.2} [{lo:+.2}, {hi:+.2}]"),
        None => "—".into(),
    }
}

pub fn render_markdown(report: &BenchmarkReport) -> String {
    let mut md = String::new();
    let cfg = &report.config;

    md.push_str("# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report\n\n");

    md.push_str("## 1. Run Configuration & Reproducibility\n\n");
    md.push_str(&format!("- **Command**: `{}`\n", cfg.command));
    md.push_str(&format!(
        "- **Total wall-clock time**: {:.1}s{}\n",
        report.total_elapsed_secs,
        if report.stopped_early_by_time_budget {
            " *(stopped early by `--time-budget-secs`)*"
        } else {
            ""
        }
    ));
    md.push_str(&format!(
        "- **Parallelism**: {} rayon threads (`--deals-per-seed {}`, `--seeds {}`, base seed `{}`, stride `{}`)\n",
        cfg.rayon_threads, cfg.deals_per_seed, cfg.seeds_requested, cfg.seed_base, cfg.seed_stride
    ));
    let seeds_preview: Vec<String> = (0..cfg.seeds_requested)
        .map(|i| (cfg.seed_base + i as u64 * cfg.seed_stride).to_string())
        .collect();
    md.push_str(&format!("- **Seeds**: `{}`\n", seeds_preview.join(", ")));
    md.push_str(&format!(
        "- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake={:.2}% (cap={:.1}bb), AIVAT MC samples={}\n",
        cfg.rake_pct * 100.0,
        cfg.rake_cap_bb,
        cfg.aivat_mc_samples
    ));
    md.push_str(&format!(
        "- **Router / solver settings**: sampling=`{}`, river_iters={}, turn_iters={}, flop_iters={}, flop_runouts={}, river_max_combos={}, postflop_max_combos={}, equity_samples={}, solver_time_budget_ms={}ms, db_mode=`{}`\n",
        cfg.sampling_mode,
        cfg.river_iterations,
        cfg.turn_iterations,
        cfg.flop_iterations,
        cfg.flop_runouts,
        cfg.river_max_combos,
        cfg.postflop_max_combos,
        cfg.equity_samples,
        cfg.solver_time_budget_ms,
        cfg.db_mode
    ));
    md.push_str("- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.\n\n");

    md.push_str("## 2. Main Results (bb/100 with 95% CIs)\n\n");
    md.push_str("| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |\n");
    md.push_str("|---|---|---:|---:|---:|---:|---:|\n");
    for r in &report.results {
        md.push_str(&format!(
            "| `{}` | `{}` | {} | {} | {} | {} | {} |\n",
            r.opponent,
            r.arm,
            r.hands,
            fmt_ci(&r.summary, "raw"),
            fmt_ci(&r.summary, "duplicate_paired"),
            fmt_ci(&r.summary, "aivat"),
            fmt_ci(&r.summary, "aivat_duplicate_paired"),
        ));
    }
    md.push('\n');

    md.push_str("## 3. Variance Reduction, Latency, Positional Splits & RNR Activations\n\n");
    md.push_str("| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |\n");
    md.push_str("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for r in &report.results {
        let vr_dup = r
            .summary
            .get("variance_reduction_dup_vs_raw")
            .and_then(Value::as_f64)
            .map(|x| format!("{x:.2}x"))
            .unwrap_or_else(|| "—".into());
        let vr_aivat = r
            .summary
            .get("variance_reduction_aivat_vs_raw")
            .and_then(Value::as_f64)
            .map(|x| format!("{x:.2}x"))
            .unwrap_or_else(|| "—".into());
        let vr_ad = r
            .variance_reduction_aivat_dup_vs_raw
            .map(|x| format!("{x:.2}x"))
            .unwrap_or_else(|| "—".into());
        let rnr_str = if r.arm == "rnr" {
            format!("{} ({:.1}%)", r.rnr_activations, r.rnr_activation_rate * 100.0)
        } else {
            "0 (—)".into()
        };
        md.push_str(&format!(
            "| `{}` | `{}` | {} | {} | {} | {:.2} | {:.2} | {} | {:+.1} / {:+.1} | {:.1} |\n",
            r.opponent,
            r.arm,
            vr_dup,
            vr_aivat,
            vr_ad,
            r.latency_p50_ms,
            r.latency_p95_ms,
            rnr_str,
            r.btn_bb_per_100,
            r.bb_bb_per_100,
            r.hands_per_sec,
        ));
    }
    md.push('\n');

    if !report.rnr_vs_gto_deltas.is_empty() {
        md.push_str("## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)\n\n");
        md.push_str("| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |\n");
        md.push_str("|---|---:|---:|---:|\n");
        for d in &report.rnr_vs_gto_deltas {
            md.push_str(&format!(
                "| `{}` | {} | {:+.2} [{:+.2}, {:+.2}] | {:+.2} [{:+.2}, {:+.2}] |\n",
                d.opponent,
                d.pairs,
                d.dup_delta_bb100,
                d.dup_ci95_low,
                d.dup_ci95_high,
                d.aivat_dup_delta_bb100,
                d.aivat_dup_ci95_low,
                d.aivat_dup_ci95_high,
            ));
        }
        md.push('\n');
    }

    md.push_str("## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics\n\n");
    md.push_str("| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |\n");
    md.push_str("|---|---|---:|---|---:|---|---|\n");
    for r in &report.results {
        let pre = r.final_street_counts.get("preflop").copied().unwrap_or(0);
        let flop = r.final_street_counts.get("flop").copied().unwrap_or(0);
        let turn = r.final_street_counts.get("turn").copied().unwrap_or(0);
        let riv = r.final_street_counts.get("river").copied().unwrap_or(0);
        let exploit_str = r
            .avg_river_exploitability_pct_pot
            .map(|x| format!("{x:.3}%"))
            .unwrap_or_else(|| "—".into());
        let tiers = r
            .summary
            .get("tier_usage")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, v)| format!("{k}={}", v.as_i64().unwrap_or(0)))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let model_str = match &r.villain_model {
            Some(vm) => {
                let archs = vm
                    .archetype_counts
                    .iter()
                    .map(|(k, v)| format!("{k}:{v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let drifts = if vm.drift_alert_counts.is_empty() {
                    "none".to_string()
                } else {
                    vm.drift_alert_counts
                        .iter()
                        .map(|(k, v)| format!("{k}:{v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                format!("{archs} (conf={:.2}; drift={drifts})", vm.mean_archetype_confidence)
            }
            None => "—".into(),
        };
        md.push_str(&format!(
            "| `{}` | `{}` | {:.1}% | {}/{}/{}/{} | {} | {} | {} |\n",
            r.opponent,
            r.arm,
            r.showdown_rate * 100.0,
            pre,
            flop,
            turn,
            riv,
            exploit_str,
            tiers,
            model_str,
        ));
    }
    md.push('\n');

    let rnr_rows: Vec<&MatchupResult> = report
        .results
        .iter()
        .filter(|r| r.villain_model.is_some())
        .collect();
    if !rnr_rows.is_empty() {
        md.push_str("### Observed Villain HUD Profiles (Mean Across RNR Seeds)\n\n");
        md.push_str("| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |\n");
        md.push_str("|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
        for r in rnr_rows {
            if let Some(vm) = &r.villain_model {
                let pct = |k: &str| vm.mean_hud_stats.get(k).copied().unwrap_or(0.0) * 100.0;
                md.push_str(&format!(
                    "| `{}` | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% | {:.1}% |\n",
                    r.opponent,
                    pct("vpip"),
                    pct("pfr"),
                    pct("three_bet"),
                    pct("fold_to_3bet"),
                    pct("flop_cbet"),
                    pct("fold_to_flop_cbet"),
                    pct("wtsd"),
                    pct("agg_freq"),
                ));
            }
        }
        md.push('\n');
    }

    md.push_str("### AIVAT bb/100 by Final Street & Extended Latency\n\n");
    md.push_str("| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |\n");
    md.push_str("|---|---|---:|---:|---:|---:|---:|---:|\n");
    for r in &report.results {
        let ev_st = |k: &str| {
            r.summary
                .get("ev_by_final_street")
                .and_then(|m| m.get(k))
                .and_then(Value::as_f64)
                .map(|x| format!("{x:+.1}"))
                .unwrap_or_else(|| "—".into())
        };
        md.push_str(&format!(
            "| `{}` | `{}` | {} | {} | {} | {} | {:.2} | {:.2} |\n",
            r.opponent,
            r.arm,
            ev_st("preflop"),
            ev_st("flop"),
            ev_st("turn"),
            ev_st("river"),
            r.latency_mean_ms,
            r.latency_p99_ms,
        ));
    }
    md.push('\n');

    md.push_str("## 6. Findings & Anomalies Contradicting Poker Expectations\n\n");
    if report.anomalies.is_empty() {
        md.push_str("No automated anomalies detected across all sanity and baseline expectation checks.\n");
    } else {
        for a in &report.anomalies {
            md.push_str(&format!(
                "- **[{}]** `{}` (`{}` / `{}`): {}\n",
                a.severity, a.check, a.opponent, a.arm, a.detail
            ));
        }
    }
    md.push('\n');

    md.push_str(&format!(
        "---\n*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp {:.0}).*\n",
        r3(report.generated_at_unix)
    ));

    let _ = json!(null);
    md
}
