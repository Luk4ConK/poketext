# Track D — Opponent Modeler Calibration Report (`crates/poketext-storage`)

## 1. Executive Summary

The 336,000-hand Track C HU benchmark (`desktop/reports/track_c_benchmarks.md`) exposed three statistical defects in `crates/poketext-storage/src/opponent.rs` (inherited from `src/poketext/modeling/opponent.py`):
1. **31.1% RNR false-positive activation rate** in stationary GTO self-play.
2. **37–50% `drift_alert` false-positive rate** on stationary opponents (`random` 8/16, `tag` 7/16, `lag` 6/16, `calling_station` 3/16) — exceeding the 5/16 rate on the actual non-stationary tilt bot.
3. **HU archetype misclassification** (`Nit_Baseline` at 20.5% VPIP classified as `GTO_Reg` in 16/16 seeds).

All three defects have been root-caused, mathematically fixed inside `crates/poketext-storage` with **100% SQLite schema and Rust/JSON API backward compatibility**, verified via unit and large-scale Monte Carlo tests (15/15 passing in release mode, zero clippy warnings), and benchmarked in release mode with a **6.1–6.6× hot-path speedup** (`get_rnr_guidance` p50 `177.1 µs -> 27.5 µs`, `record_hand` unchanged at `55.2 µs`).

---

## 2. Root-Cause Analysis & Mathematical Derivations

### Defect 1: RNR False Positives in GTO Self-Play (31.1%)

Two independent root causes compounded each other:

1. **Cause A — Hardcoded 6-max priors applied to HU and Full Ring**:
   `ARCHETYPES["GTO_Reg"]` was fixed to 6-max cash-game frequencies (`preflop_rfi` raise 28%, `preflop_vs_open` fold 56%, `flop_cbet` bet 55%). In 100bb HU NLHE, solver equilibrium opens ~78% on BTN (`~78.5%` overall VPIP), defends ~74% in BB, and (because `classify_node_key` maps both OOP checks-to-aggressor and IP c-bets to `flop_cbet`) checks ~62% / bets ~38% across unopened flop decisions. Applying 6-max priors to HU play guaranteed permanent certified TV divergence even against a balanced HU GTO player.

2. **Cause B — Estimator/CI sample-size mismatch (`n_eff` vs `n_total`)**:
   The original `compute_node_posterior` formed `posterior` purely from EWMA counts (`ewmas`, decay $\lambda = 0.96$), whose sum of weights asymptotes to $n_{\text{ewma}} \to \frac{1}{1-\lambda} = 25$ and whose Kish effective sample size asymptotes to:
   $$n_{\text{Kish,ewma}} = \frac{\left(\sum_{k=0}^{n-1} \lambda^k\right)^2}{\sum_{k=0}^{n-1} \lambda^{2k}} \xrightarrow{n \to \infty} \frac{1+\lambda}{1-\lambda} = 49.0.$$
   Meanwhile, `ci95_radius` was evaluated at:
   $$n_{\text{eff,buggy}} = n_{\text{ewma}} + (n_{\text{total}} - n_{\text{ewma}}) e^{-5 \cdot \text{drift\_score}},$$
   which grows linearly with $n_{\text{total}}$ while the sampling variance of `posterior` stays $\Omega(1/49)$. Even with **zero prior mismatch**, a 200-seed × 1,500-hand Monte Carlo simulation confirmed the old formula produced **21.0%–35.0% end-of-session RNR false positives** (and diverges toward 100% as $n \to \infty$).

#### Fix: Format-Aware Priors + Exact Kish Stationarity-Adaptive Posterior

1. **Exact closed-form $S_2$ and Kish $n_{\text{eff}}$ (zero schema changes)**:
   From the already-stored `n_ewma` $= \frac{1 - \lambda^n}{1 - \lambda}$ and $\lambda = \text{db.ewma\_decay()}$, we have $\lambda^n = 1 - (1 - \lambda) n_{\text{ewma}}$ and:
   $$S_2 = \sum_{k=0}^{n-1} \lambda^{2k} = \frac{1 - \lambda^{2n}}{1 - \lambda^2} = n_{\text{ewma}} \cdot \frac{2 - (1 - \lambda) n_{\text{ewma}}}{1 + \lambda},$$
   clamped safely to $[n_{\text{ewma}}^2 / n_{\text{total}},\, n_{\text{ewma}}]$.

2. **Exact EWMA-vs-cumulative variance identity**:
   For stationary i.i.d. draws $X_1, \dots, X_n$ with probabilities $p_a$, the exact variance of $\hat{p}^{\text{ewma}}_a - \hat{p}^{\text{cum}}_a$ is:
   $$\text{Var}\!\left(\hat{p}^{\text{ewma}}_a - \hat{p}^{\text{cum}}_a\right) = p_a(1 - p_a) \sum_{k=0}^{n-1}\left(\frac{\lambda^k}{n_{\text{ewma}}} - \frac{1}{n}\right)^2 = p_a(1 - p_a)\underbrace{\left(\frac{1}{n_{\text{Kish,ewma}}} - \frac{1}{n}\right)}_{v_{\text{diff}}}.$$
   Using the variance-stabilized Hellinger distance $H^2(\hat{p}^{\text{ewma}}, \hat{p}^{\text{cum}}) = \sum_a \left(\sqrt{\hat{p}^{\text{ewma}}_a} - \sqrt{\hat{p}^{\text{cum}}_a}\right)^2$ avoids division by rare-action probabilities and yields:
   $$\chi^2_{\text{node}} = \frac{4 H^2}{v_{\text{diff}}} \xrightarrow{d} \chi^2_{K-1} \quad \text{under stationarity.}$$

3. **Matched blended estimator and exact Kish $n_{\text{eff}}$**:
   With stationarity weight $\gamma = 1$ when $\chi^2_{\text{node}} \le \chi^2_{\text{soft}}$ (`6.0` for $K=2$, `8.5` for $K=3$) and $\gamma = \exp(-0.25(\chi^2_{\text{node}} - \chi^2_{\text{soft}}))$ otherwise, define blended weights $w_k = (1-\gamma)\lambda^k + \gamma$:
   $$W_1 = (1-\gamma)n_{\text{ewma}} + \gamma n, \qquad W_2 = (1-\gamma)^2 S_2 + 2\gamma(1-\gamma)n_{\text{ewma}} + \gamma^2 n, \qquad n_{\text{eff}} = \frac{W_1^2}{W_2}.$$
   The Dirichlet posterior blends the prior with the **same** weighted empirical distribution $\hat{p}^{\text{blend}}_a = \frac{(1-\gamma)E_a + \gamma C_a}{W_1}$ at weight $n_{\text{eff}}$, and `anytime_wilson_radius` is evaluated at that exact $n_{\text{eff}}$:
   - Stationary player ($\gamma = 1$): `posterior` uses full cumulative counts and $n_{\text{eff}} = n_{\text{total}}$, achieving sharp $O(1/\sqrt{n})$ leak detection with `< 1%` false positives even at 3,000+ hands.
   - Drifting player ($\gamma \to 0$): `posterior` tracks recent EWMA counts and $n_{\text{eff}} \to n_{\text{Kish,ewma}} \le 49$, widening `ci95_radius` to match EWMA variance.

---

### Defect 2: `drift_alert` False Positives on Stationary Opponents (37–50%)

1. **Cause A — Permanent cumulative `big_pots_lost >= 1`**:
   `session.big_pots_lost` is a lifetime cumulative counter that never decays or resets. Over a 1,500-hand session, every stationary opponent eventually loses at least one 25bb+ pot, permanently latching `tilt_context = true` and dropping the drift threshold from `0.28` to `0.20`.
2. **Cause B — Uncalibrated fixed L1 thresholds + chronically losing fish**:
   At $n_{\text{Kish,ewma}} = 49$ and $p = 0.50$, $\text{SD}(\hat{p}^{\text{ewma}} - \hat{p}^{\text{cum}}) = 0.0714$, so a single binary node crosses $L_1 \ge 0.28$ ~5% of the time and $L_1 \ge 0.20$ ~16% of the time; across 6–9 eligible nodes this yields 30–65% point-in-time false alarms. In addition, a chronically losing stationary bot (`Random` losing `-5 bb/hand`) permanently keeps `recent_net_bb_ewma ≈ -50 <= -25`.

#### Fix: Hellinger $\chi^2$ Drift Test + Exponentially Decaying Tilt Context

1. **Decaying recent big-pot-loss score (`RECENT_BIG_POT_DECAY = 0.92`)**:
   `PoketextDb` maintains an exponentially decaying per-player `recent_big_pots_lost` score in memory (updated on `record_hand`, lazily backfilled from the last 30 hands on cold-cache DB reopen — zero SQLite schema changes; `session.big_pots_lost` remains intact for UI/schema compatibility). A single cooler fades below `0.35` after ~13 quiet hands and below `0.10` after 30 hands.
2. **Baseline-adjusted excess recent loss**:
   `excess_recent_loss = recent_net_bb_ewma - min(0, session_net_bb / hands_played) * ((1 - 0.90^h)/0.10)` distinguishes a sudden downswing from a chronically losing stationary fish.
3. **Statistically controlled multi-node trigger** (eligibility `n_total >= 20 && n_ewma >= 10`):
   - Single-node Bonferroni-adjusted Hellinger $\chi^2$ $p$-value: `min_p_adj < 0.0005 && max_drift >= 0.22`
   - Preflop-entry pair (`preflop_rfi` + `preflop_vs_open`, exact $\chi^2_4$ tail $(1 + x/2)e^{-x/2} < 0.0005$ && `pre_max_drift >= 0.22`) — essential for tight$\leftrightarrow$loose shifts where postflop nodes contain mostly data from the looser phase
   - All-node Wilson-Hilferty combined $Z$: `z_comb >= 3.6 && max_drift >= 0.22`
   - Active decaying `tilt_context` (`recent_big_pots_lost >= 0.35 || excess_recent_loss <= -25.0`) + aggression surge (`agg_delta >= 0.05 || max_agg_delta >= 0.10`): tightens slightly to `p < 0.003` / `z_comb >= 3.0` with `max_drift >= 0.20` (still `< 0.15%` one-sided false-alarm rate even immediately after a cooler).

---

### Defect 3: Format-Aware Archetype Priors & HU Misclassification

Added `TableFormat` (`HeadsUp`, `SixMax`, `FullRing`) inferred automatically from `tables.game_type` (`nlhe_hu`/`hu`/`2-max` $\to$ `HeadsUp`, `nlhe_9max`/`full_ring`/`fr` $\to$ `FullRing`, `nlhe_6max` or unknown/missing $\to$ `SixMax`), with three calibrated tables (`ARCHETYPES_HU`, `ARCHETYPES_6MAX` = `ARCHETYPES`, `ARCHETYPES_FULL_RING`):

| Format | `GTO_Reg` RFI (`fold/call/raise`) | `GTO_Reg` vs Open (`f/c/r`) | `GTO_Reg` vs 3-Bet (`f/c/r`) | `GTO_Reg` Flop Unopened (`chk/bet`) | `GTO_Reg` Flop vs Bet (`f/c/r`) |
|---|---|---|---|---|---|
| **Heads-Up (2-max)** | `0.18 / 0.04 / 0.78` (~78.5% VPIP) | `0.26 / 0.54 / 0.20` | `0.48 / 0.38 / 0.14` | `0.62 / 0.38` (OOP chk + IP cbet) | `0.36 / 0.50 / 0.14` |
| **6-Max (default)** | `0.68 / 0.04 / 0.28` | `0.56 / 0.32 / 0.12` | `0.52 / 0.34 / 0.14` | `0.45 / 0.55` | `0.38 / 0.48 / 0.14` |
| **Full Ring (9-max)** | `0.76 / 0.03 / 0.21` | `0.64 / 0.27 / 0.09` | `0.56 / 0.32 / 0.12` | `0.44 / 0.56` | `0.42 / 0.46 / 0.12` |

In HU, `Nit` (`preflop_rfi` `0.72/0.06/0.22`, `preflop_vs_open` `0.74/0.19/0.07`, moderate postflop folds `0.46–0.52` reflecting its narrow strong range entering flops) cleanly separates from `TAG` (`0.42/0.04/0.54` RFI) and `GTO_Reg` (`0.18/0.04/0.78` RFI). Note on `TAG_Baseline` from Track C: as noted in `track_c_benchmarks.md`, `HeuristicBaseline::tight_aggressive` in `poketext-tables` currently limps ~45% from BTN in HU (`61.7% VPIP / 16.7% PFR`, `3.0%` fold to c-bet); our HU `TAG` prior is calibrated to true poker-fundamental HU TAG play (~58% BTN VPIP / 54% RFI, 54% c-bet) rather than fitting a baseline-bot quirk.

---

## 3. Intentional Improvements Over Python Spec & API Compatibility

All intentional divergences from `src/poketext/modeling/opponent.py` are documented in `crates/poketext-storage/src/lib.rs`:
- **Backward compatibility preserved**: SQLite schema is byte-for-byte identical (existing `data/poketext.db` and `py_modeler.db` open and write cleanly). All existing public structs, trait impls (`HandStore`, `OpponentModel`), method signatures, and 6-max constants (`ARCHETYPES`, `gto_baseline`, `archetype_node`) are unchanged.
- **Additive extensions**: `TableFormat` enum, `ARCHETYPES_HU` / `ARCHETYPES_6MAX` / `ARCHETYPES_FULL_RING`, `OpponentModeler::{with_default_format, profile_for_format, rnr_guidance_for_format}`, `PoketextDb::{player_game_type, player_recent_big_pots_lost}`, and `"table_format"` appended at the end of `OpponentProfile::to_value()`.
- **Updated legacy fixture test (`tests::matches_python_modeler_output`)**: Updated to assert exact `2e-6` agreement with the Python fixture on all unchanged fields (`archetype_probs`, `hud_stats`, `sizing_tells`, `cumulative`, `ewma`, `drift_score`, `drift_alert`, session fields, and original key ordering prefix) while allowing the calibrated Kish `posterior` / `ci95_radius` / `rnr_p` values and appended `"table_format": "6max"`.

---

## 4. Verification: Unit & Monte Carlo Statistical Tests

### Commands Executed
```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = "target-qd"
Set-Location C:\Users\pluka\.t3\projects\poketext\desktop
cargo test -p poketext-storage --release -- --nocapture
cargo clippy -p poketext-storage --all-targets -- -D warnings
```

- **`cargo test -p poketext-storage --release`**: **15 passed, 0 failed** (11.1s runtime covering >240,000 simulated hands through real SQLite + `OpponentModeler`).
- **`cargo clippy -p poketext-storage --all-targets -- -D warnings`**: **0 warnings, 0 errors**.

### Observed Monte Carlo Results (Exact Test Output)

#### A. Stationary GTO RNR False-Positive Rate & Exploitable Activation (`monte_carlo_gto_rnr_false_positive_control_and_exploit_activation`)
Seeds: `9000 + k*1000` (1,500 hands/seed, checked every 25 hands across all 6 postflop nodes); long horizon `42000+` (3,000 hands across all 9 nodes); exploit activation `12000 + k*97` (8 seeds × 300 hands).

| Scenario | Format | Seeds × Hands | Activations / Queries | Rate | Before (Track C / Old Math) |
|---|---|---|---:|---:|---:|
| Stationary GTO | Heads-Up | 16 × 1,500 | `17 / 5,760` | **0.30%** | 31.1% (Track C) / 21–35% (old CI) |
| Stationary GTO | 6-Max | 8 × 1,500 | `0 / 2,880` | **0.00%** | 21–35% (old CI at large $n$) |
| Stationary GTO | Full Ring | 8 × 1,500 | `0 / 2,880` | **0.00%** | 21–35% (old CI at large $n$) |
| Stationary GTO (long horizon) | Heads-Up | 1 × 3,000 | `0 / 540` | **0.00%** | >40% (diverges as $n \to \infty$) |
| Exploitable `Loose_Passive` (`flop_vs_cbet`) | Heads-Up | 8 × 300 | `8 / 8` (`rnr_p > 0.08`) | **100.0%** | — |
| Exploitable `Nit` (`preflop_rfi`) | Heads-Up | 8 × 300 | `8 / 8` (`rnr_p > 0.08`) | **100.0%** | — |
| Exploitable `LAG` (`flop_cbet`) | Heads-Up | 8 × 300 | `8 / 8` (`rnr_p > 0.08`) | **100.0%** | — |
| Exploitable `Maniac` (`flop_cbet`) | Heads-Up | 8 × 300 | `8 / 8` (`rnr_p > 0.08`) | **100.0%** | — |

#### B. Stationary Drift False-Alarm Rate (with Periodic Coolers) & Tilt Detection/Recovery (`monte_carlo_stationary_drift_false_alarm_control_and_tilt_recovery`)
Seeds: `2026 + k*1000` (16 seeds × 1,500 hands = 24,000 hands per archetype, 168,000 hands total; periodic 35bb coolers every 40–80 hands so `big_pots_lost >= 10` on every seed, plus `-5 bb/hand` chronic loss on `Random`). Tilt+recovery: `7000 + k*100` (16 seeds: 100h HU Nit $\to$ 45h HU Maniac + coolers $\to$ 180h return to HU Nit).

| Opponent (HU) | End-of-Session Alerts | Periodic Check Alerts (every 50h) | Periodic Rate | Track C Before |
|---|---:|---:|---:|---:|
| Stationary `GTO_Reg` | **0 / 16** | `1 / 480` | 0.208% | 1 / 16 |
| Stationary `TAG` | **0 / 16** | `0 / 480` | 0.000% | 7 / 16 |
| Stationary `LAG` | **0 / 16** | `0 / 480` | 0.000% | 6 / 16 |
| Stationary `Nit` | **0 / 16** | `0 / 480` | 0.000% | 1 / 16 |
| Stationary `Loose_Passive` | **0 / 16** | `0 / 480` | 0.000% | 3 / 16 |
| Stationary `Maniac` | **0 / 16** | `2 / 480` | 0.417% | — |
| Stationary `Random` (`-5 bb/h`) | **0 / 16** | `0 / 480` | 0.000% | 8 / 16 |
| **Non-stationary Tilt + Recovery** | **Detected 16 / 16 (100%)** | **Cleared after return: 15 / 16 (93.8%)** | — | 5 / 16 at hand 1500 |

#### C. Archetype Classification (`format_aware_archetype_classification_hu_sixmax_fullring_and_track_c_baselines`)
- All 18 `(TableFormat × Archetype)` pairs (`HeadsUp`, `SixMax`, `FullRing` × 6 archetypes, 6 seeds × 250 hands each, seeds `31000 + k*131`): **100% pass** ($\ge 5/6$ per cell).
- Track C HU `Nit_Baseline` observed distribution (`20.5%` VPIP, `9.1%` PFR, `5.2%` fold-to-3bet, `11.7%` fold-to-flop-cbet, 16 seeds × 400 hands, seeds `51000 + k*73`): **`Nit` in 16 / 16 seeds** (previously `GTO_Reg` in 16/16).

---

## 5. Release Hot-Path Performance Benchmark (Before vs After)

Command:
```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = "target-qd"
Set-Location C:\Users\pluka\.t3\projects\poketext\desktop
cargo run -p poketext-storage --example bench_modeler --release
```
Workload: 1,500-hand in-memory SQLite DB (`seed = 2026`), 200 warmup iterations + 5,000 timed iterations per operation.

| Operation | Before (mean / p50 / p95) | After (mean / p50 / p95) | Speedup |
|---|---:|---:|---:|
| `record_hand` | `54.96 µs` | `55.21 µs` | **1.00× (parity)** |
| `profile` (typed) | `181.73 / 176.10 / 216.50 µs` | `29.73 / 29.10 / 33.10 µs` | **6.11× faster** |
| `rnr_guidance` (typed) | `172.92 / 170.70 / 191.70 µs` | `26.18 / 25.40 / 29.00 µs` | **6.61× faster** |
| `get_rnr_guidance` (trait JSON) | `179.26 / 177.10 / 197.60 µs` | `28.12 / 27.50 / 29.70 µs` | **6.37× faster** |
| `get_profile` (trait JSON) | `334.11 / 332.80 / 375.90 µs` | `129.29 / 124.80 / 156.60 µs` | **2.58× faster** |

Optimizations driving the speedup:
- Prepared-statement caching (`prepare_cached`) across all `player_model_data` / `player_snapshot` queries.
- Dedicated `player_model_data` hot path skipping unused `player_showdowns` (always) and `player_sizing_events` / HUD stats (in `rnr_guidance`).
- In-memory `DbCache` (`table_id -> game_type`, `player_id -> last_table`, decaying `recent_big_pots_lost`) inside the existing connection mutex (zero extra lock acquisitions).
- Allocation-free `py_round` via `f64::round_ties_even`.

---

## 6. Readiness for Integrated `poketext-bench` Re-Run

`crates/poketext-storage` is complete, verified, clippy-clean, and ready for the director's integrated release `poketext-bench` run once Track B's HU preflop fixes land in `poketext-engine`:
- `match_runner.rs` already calls `db.upsert_table` with `game_type: "nlhe_hu"`, so `OpponentModeler` will automatically activate `TableFormat::HeadsUp` with zero caller changes required.
- Expected impact on the integrated Track C re-run:
  - `self_play / rnr` false-positive RNR rate drops from `31.1%` to near `0%` once Track B brings HU GTO preflop into equilibrium (~75–82% VPIP).
  - Stationary `drift_alert` false alarms (`random`, `tag`, `lag`, `calling_station`, `self_play`, `nit`) drop from `1–8 / 16` seeds to `~0 / 16`.
  - `Nit_Baseline` classifies as `Nit` (16/16) rather than `GTO_Reg`.
  - Note: `TAG_Baseline`'s 62/17 limping behavior in HU originates in `poketext-tables/src/baselines.rs` (`HeuristicBaseline::tight_aggressive`) and is outside `poketext-storage`'s scope.


---

## 7. Post-Integration Alignment & 336,000-Hand Integrated Verification

After Track B landed its solver-calibrated 100bb HU preflop tables in `poketext-engine`, a 4-seed diagnostic probe (`reports/track_d/probe_selfplay_post.json`) showed that `classify_node_key` aggregates both OOP checks-to-aggressor and IP bets across unopened streets, giving true HU GTO aggregate bet rates of `~29%` flop / `~19%` turn / `~19%` river and HU BB defense of `30% fold / 55% call / 15% 3-bet`.

Aligning `ARCHETYPES_HU["GTO_Reg"]` (and keeping `Loose_Passive` strictly more passive on unopened streets) in `crates/poketext-storage/src/opponent.rs` produced:
- **15/15 `poketext-storage` release tests passing** and **0 clippy warnings**.
- **4-seed `self_play` probe (`probe_selfplay_aligned.json`, 6,000 hands)**: `0 / 14,084` RNR activations (`0.000%`), `GTO_Reg` 4/4, `drift = none` 4/4.
- **Full 336,000-hand integrated Track C re-run (`reports/track_c_benchmarks_post_quality.md`, same 16 seeds `2026..17026`)**:
  - **0 anomalies flagged** across all 14 arms.
  - `self_play / rnr`: RNR activation rate dropped from `31.1%` (`10,929`) to **`0.7%` (`369`)**, `GTO_Reg` **16/16** (`conf = 1.00`), `drift = none`, AIVAT+Dup = **`-0.15 bb/100`** (`[-9.28, +8.97]`).
  - Stationary `drift_alert` false alarms across all 6 stationary opponents (`self_play`, `calling_station`, `nit`, `random`, `tag`, `lag`): **`0 / 96`** (down from `26 / 96`).
  - `nit`: **`Nit` 16/16** (previously `GTO_Reg` 16/16); `tag`: **`TAG` 12/16** (previously `0/16`).
  - Adaptive RNR paired gains over GTO: `calling_station` `+96.30`, `tag` `+53.52`, `lag` `+61.01`, `tilt` `+48.97` bb/100.
