# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-all\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.05 --rake-cap-bb 2.0 --json-out reports/benchmark_results_rake5.json --md-out reports/track_c_benchmarks_rake5.md`
- **Total wall-clock time**: 213.8s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=5.00% (cap=2.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | -16.83 [-34.13, +0.47] | -16.83 [-27.89, -5.76] | -9.04 [-20.40, +2.33] | -9.04 [-17.32, -0.75] |
| `self_play` | `rnr` | 24000 | -15.04 [-32.45, +2.37] | -15.04 [-26.41, -3.66] | -10.28 [-21.80, +1.25] | -10.28 [-18.67, -1.88] |
| `calling_station` | `gto` | 24000 | +9.79 [-19.55, +39.13] | +9.79 [-14.38, +33.97] | +3.01 [-18.52, +24.55] | +3.01 [-16.05, +22.07] |
| `calling_station` | `rnr` | 24000 | +196.03 [+164.54, +227.51] | +196.03 [+171.44, +220.62] | +200.43 [+177.11, +223.75] | +200.43 [+180.46, +220.40] |
| `nit` | `gto` | 24000 | +19.07 [+3.66, +34.48] | +19.07 [+6.00, +32.13] | +22.63 [+12.10, +33.16] | +22.63 [+13.23, +32.03] |
| `nit` | `rnr` | 24000 | +25.70 [+10.24, +41.16] | +25.70 [+12.44, +38.96] | +28.50 [+18.03, +38.97] | +28.50 [+19.07, +37.93] |
| `random` | `gto` | 24000 | +638.35 [+592.63, +684.06] | +638.35 [+595.39, +681.30] | +612.69 [+580.06, +645.33] | +612.69 [+580.37, +645.01] |
| `random` | `rnr` | 24000 | +665.63 [+619.67, +711.60] | +665.63 [+622.37, +708.90] | +649.18 [+616.33, +682.02] | +649.18 [+617.05, +681.31] |
| `tag` | `gto` | 24000 | +34.56 [+7.82, +61.30] | +34.56 [+12.02, +57.10] | +34.66 [+15.57, +53.74] | +34.66 [+17.38, +51.93] |
| `tag` | `rnr` | 24000 | +133.91 [+104.97, +162.84] | +133.91 [+110.56, +157.25] | +137.75 [+117.57, +157.93] | +137.75 [+120.05, +155.46] |
| `lag` | `gto` | 24000 | +81.47 [+47.12, +115.83] | +81.47 [+51.97, +110.97] | +95.14 [+70.19, +120.08] | +95.14 [+72.39, +117.89] |
| `lag` | `rnr` | 24000 | +317.60 [+276.03, +359.18] | +317.60 [+284.66, +350.55] | +317.99 [+289.52, +346.46] | +317.99 [+293.31, +342.67] |
| `tilt` | `gto` | 24000 | +149.94 [+110.20, +189.68] | +149.94 [+114.68, +185.21] | +158.93 [+129.79, +188.06] | +158.93 [+131.53, +186.33] |
| `tilt` | `rnr` | 24000 | +489.62 [+444.09, +535.15] | +489.62 [+450.87, +528.37] | +489.72 [+457.64, +521.81] | +489.72 [+460.61, +518.84] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 2.44x | 2.32x | 4.36x | 2.52 | 9.70 | 0 (—) | +4.3 / -38.0 | 1168.3 |
| `self_play` | `rnr` | 2.34x | 2.28x | 4.30x | 2.77 | 9.96 | 6571 (13.2%) | +6.3 / -36.4 | 1110.0 |
| `calling_station` | `gto` | 1.47x | 1.86x | 2.37x | 3.99 | 10.20 | 0 (—) | +42.2 / -22.6 | 1019.1 |
| `calling_station` | `rnr` | 1.64x | 1.82x | 2.49x | 5.19 | 12.14 | 75011 (93.3%) | +280.8 / +111.3 | 832.5 |
| `nit` | `gto` | 1.39x | 2.14x | 2.69x | 0.01 | 7.59 | 0 (—) | +27.0 / +11.1 | 6917.8 |
| `nit` | `rnr` | 1.36x | 2.18x | 2.69x | 0.13 | 8.37 | 16516 (67.8%) | +36.8 / +14.6 | 5707.4 |
| `random` | `gto` | 1.13x | 1.96x | 2.00x | 0.02 | 6.96 | 0 (—) | +402.4 / +874.3 | 3702.8 |
| `random` | `rnr` | 1.13x | 1.96x | 2.05x | 0.15 | 8.07 | 24379 (55.3%) | +553.0 / +778.2 | 2829.5 |
| `tag` | `gto` | 1.41x | 1.96x | 2.40x | 2.81 | 9.62 | 0 (—) | +59.4 / +9.7 | 2046.8 |
| `tag` | `rnr` | 1.54x | 2.06x | 2.67x | 3.59 | 10.77 | 39747 (77.7%) | +151.8 / +116.1 | 1704.6 |
| `lag` | `gto` | 1.36x | 1.90x | 2.28x | 2.92 | 9.41 | 0 (—) | +117.2 / +45.7 | 1514.1 |
| `lag` | `rnr` | 1.59x | 2.13x | 2.84x | 4.23 | 10.40 | 59685 (89.5%) | +296.1 / +339.1 | 1283.1 |
| `tilt` | `gto` | 1.27x | 1.86x | 2.10x | 2.85 | 8.75 | 0 (—) | +143.6 / +156.2 | 1482.3 |
| `tilt` | `rnr` | 1.38x | 2.01x | 2.44x | 4.11 | 10.06 | 65910 (91.9%) | +476.9 / +502.4 | 1222.6 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | +1.79 [-5.66, +9.23] | -1.24 [-6.83, +4.36] |
| `calling_station` | 12000 | +186.24 [+160.24, +212.24] | +197.42 [+175.50, +219.33] |
| `nit` | 12000 | +6.63 [-3.65, +16.91] | +5.87 [-2.35, +14.09] |
| `random` | 12000 | +27.29 [-26.91, +81.49] | +36.48 [-4.27, +77.23] |
| `tag` | 12000 | +99.35 [+76.16, +122.53] | +103.10 [+84.67, +121.53] |
| `lag` | 12000 | +236.13 [+201.24, +271.03] | +222.85 [+195.43, +250.27] |
| `tilt` | 12000 | +339.68 [+299.28, +380.08] | +330.80 [+298.64, +362.95] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 20.6% | 13851/2211/1685/6253 | 0.256% | preflop_lookup=23070, dcfr_flop_solver=11823, dcfr_turn_solver=8547, dcfr_river_solver=6397 | — |
| `self_play` | `rnr` | 20.6% | 13891/2176/1671/6262 | 0.254% | preflop_lookup=23106, dcfr_flop_solver=11773, dcfr_turn_solver=8553, dcfr_river_solver=6398 | GTO_Reg:16 (conf=1.00; drift=none) |
| `calling_station` | `gto` | 53.5% | 4095/2433/2240/15232 | 0.406% | preflop_lookup=24843, dcfr_flop_solver=22821, dcfr_turn_solver=19370, dcfr_river_solver=16259 | — |
| `calling_station` | `rnr` | 51.2% | 4682/2310/2255/14753 | 0.356% | preflop_lookup=24756, dcfr_flop_solver=21827, dcfr_turn_solver=18405, dcfr_river_solver=15378 | Loose_Passive:16 (conf=1.00; drift=none) |
| `nit` | `gto` | 5.5% | 20729/857/638/1776 | 0.352% | preflop_lookup=15465, dcfr_flop_solver=4106, dcfr_turn_solver=2799, dcfr_river_solver=1783 | — |
| `nit` | `rnr` | 5.6% | 20657/895/627/1821 | 0.354% | preflop_lookup=15540, dcfr_flop_solver=4216, dcfr_turn_solver=2795, dcfr_river_solver=1820 | Nit:16 (conf=1.00; drift=none) |
| `random` | `gto` | 13.7% | 13475/4379/1911/4235 | 0.310% | preflop_lookup=23532, dcfr_flop_solver=12298, dcfr_turn_solver=5661, dcfr_river_solver=2896 | — |
| `random` | `rnr` | 13.8% | 13570/4420/1811/4199 | 0.282% | preflop_lookup=23337, dcfr_flop_solver=12379, dcfr_turn_solver=5545, dcfr_river_solver=2791 | TAG:16 (conf=1.00; drift=none) |
| `tag` | `gto` | 20.3% | 12857/2507/2054/6582 | 0.335% | preflop_lookup=21344, dcfr_flop_solver=14078, dcfr_turn_solver=10246, dcfr_river_solver=7069 | — |
| `tag` | `rnr` | 19.2% | 12856/2681/2190/6273 | 0.287% | preflop_lookup=21445, dcfr_flop_solver=14083, dcfr_turn_solver=9436, dcfr_river_solver=6215 | Loose_Passive:4, TAG:12 (conf=0.97; drift=none) |
| `lag` | `gto` | 23.4% | 7673/4536/3655/8136 | 0.281% | preflop_lookup=25691, dcfr_flop_solver=21526, dcfr_turn_solver=14514, dcfr_river_solver=8782 | — |
| `lag` | `rnr` | 23.5% | 7928/4530/3764/7778 | 0.258% | preflop_lookup=25608, dcfr_flop_solver=21578, dcfr_turn_solver=12647, dcfr_river_solver=6835 | LAG:16 (conf=1.00; drift=none) |
| `tilt` | `gto` | 23.8% | 6469/5180/4037/8314 | 0.235% | preflop_lookup=27650, dcfr_flop_solver=23862, dcfr_turn_solver=15594, dcfr_river_solver=8784 | — |
| `tilt` | `rnr` | 24.1% | 6706/5073/4111/8110 | 0.204% | preflop_lookup=27452, dcfr_flop_solver=23812, dcfr_turn_solver=13471, dcfr_river_solver=7009 | Maniac:16 (conf=1.00; drift=tilt_aggression_spike:1) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 71.5% | 51.2% | 16.2% | 49.2% | 28.5% | 36.4% | 49.0% | 20.7% |
| `calling_station` | 97.6% | 8.5% | 8.0% | 0.0% | 28.7% | 0.1% | 63.6% | 20.2% |
| `nit` | 20.5% | 8.9% | 9.1% | 9.7% | 49.1% | 11.0% | 40.4% | 37.8% |
| `random` | 66.9% | 33.1% | 33.1% | 46.8% | 50.8% | 41.9% | 31.8% | 39.7% |
| `tag` | 62.0% | 16.8% | 16.7% | 8.6% | 49.9% | 5.2% | 41.3% | 37.7% |
| `lag` | 89.0% | 25.4% | 24.8% | 0.5% | 60.9% | 13.8% | 35.2% | 47.9% |
| `tilt` | 97.6% | 31.9% | 31.1% | 0.0% | 70.1% | 6.8% | 33.4% | 55.7% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | +1.1 | -19.8 | -31.8 | -21.6 | 3.09 | 11.61 |
| `self_play` | `rnr` | -0.1 | -16.2 | -40.0 | -22.9 | 3.27 | 11.84 |
| `calling_station` | `gto` | -72.9 | -105.0 | -367.7 | +95.2 | 4.20 | 12.59 |
| `calling_station` | `rnr` | -66.6 | -70.8 | -269.2 | +399.4 | 5.26 | 16.29 |
| `nit` | `gto` | +35.6 | -135.0 | -335.9 | +75.8 | 1.90 | 10.43 |
| `nit` | `rnr` | +38.4 | -123.3 | -327.8 | +113.5 | 2.19 | 10.87 |
| `random` | `gto` | +170.4 | +1364.1 | +498.7 | +1294.4 | 2.10 | 9.94 |
| `random` | `rnr` | +168.2 | +1276.3 | +900.9 | +1434.8 | 2.66 | 11.39 |
| `tag` | `gto` | -6.0 | -147.7 | -396.0 | +318.0 | 3.24 | 11.23 |
| `tag` | `rnr` | -8.8 | -103.0 | -257.3 | +678.9 | 3.90 | 14.72 |
| `lag` | `gto` | -83.3 | -148.7 | -429.0 | +634.8 | 3.33 | 11.31 |
| `lag` | `rnr` | -80.5 | -73.5 | -261.9 | +1232.8 | 4.05 | 13.02 |
| `tilt` | `gto` | -135.8 | -193.8 | -548.2 | +951.3 | 3.20 | 10.94 |
| `tilt` | `rnr` | -126.9 | -115.5 | -384.2 | +1821.2 | 4.02 | 12.93 |

## 6. Findings & Anomalies Contradicting Poker Expectations

- **[HIGH]** `self_play_zero_ev` (`self_play` / `gto`): GTO self-play AIVAT+dup is -9.04 bb/100 (95% CI [-17.32, -0.75]), excluding 0.0 — indicates seat/symmetry bias or RNG correlation.
- **[HIGH]** `self_play_dup_zero_ev` (`self_play` / `gto`): GTO self-play duplicate-paired is -16.83 bb/100 (95% CI [-27.89, -5.76]), excluding 0.0.
- **[MEDIUM]** `rnr_false_positive_self_play` (`self_play` / `rnr`): Adaptive RNR activated on 13.2% of decisions (6571 / 49830) against a stationary GTO self-play opponent (expected near 0%; likely HU vs 6-max GTO_Reg prior mismatch in poketext-storage).
- **[MEDIUM]** `must_beat_weak_baseline` (`calling_station` / `gto`): GTO arm does not significantly beat calling_station (+3.01 bb/100, AIVAT+dup 95% CI [-16.05, +22.07]).

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1797801966).*
