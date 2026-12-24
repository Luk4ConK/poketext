# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-all\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.0 --rake-cap-bb 0.0 --json-out reports/benchmark_results_wave3_0rake.json --md-out reports/track_c_benchmarks_wave3_0rake.md`
- **Total wall-clock time**: 709.1s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=0.00% (cap=0.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | -1.80 [-21.10, +17.50] | -1.80 [-13.51, +9.91] | -0.81 [-14.30, +12.69] | -0.81 [-10.63, +9.02] |
| `self_play` | `rnr` | 24000 | -1.91 [-21.12, +17.30] | -1.91 [-13.32, +9.51] | -1.77 [-15.05, +11.50] | -1.77 [-11.25, +7.70] |
| `calling_station` | `gto` | 24000 | +13.69 [-16.21, +43.59] | +13.69 [-10.44, +37.82] | +8.54 [-13.56, +30.63] | +8.54 [-10.51, +27.59] |
| `calling_station` | `rnr` | 24000 | +455.41 [+418.27, +492.55] | +455.41 [+427.06, +483.76] | +456.05 [+427.89, +484.21] | +456.05 [+432.89, +479.21] |
| `nit` | `gto` | 24000 | +26.66 [+10.99, +42.33] | +26.66 [+13.10, +40.22] | +28.49 [+17.60, +39.38] | +28.49 [+18.62, +38.36] |
| `nit` | `rnr` | 24000 | +23.83 [+8.13, +39.53] | +23.83 [+10.47, +37.19] | +26.86 [+16.09, +37.63] | +26.86 [+17.23, +36.48] |
| `random` | `gto` | 24000 | +723.78 [+674.79, +772.77] | +723.78 [+677.71, +769.86] | +719.21 [+683.06, +755.36] | +719.21 [+683.48, +754.95] |
| `random` | `rnr` | 24000 | +853.80 [+804.29, +903.31] | +853.80 [+807.19, +900.42] | +837.73 [+801.51, +873.95] | +837.73 [+801.88, +873.59] |
| `tag` | `gto` | 24000 | +26.59 [-1.05, +54.22] | +26.59 [+3.46, +49.71] | +32.30 [+12.30, +52.30] | +32.30 [+14.43, +50.17] |
| `tag` | `rnr` | 24000 | +154.60 [+122.94, +186.26] | +154.60 [+129.48, +179.72] | +173.71 [+151.40, +196.02] | +173.71 [+154.28, +193.14] |
| `lag` | `gto` | 24000 | +59.09 [+23.63, +94.56] | +59.09 [+29.00, +89.18] | +67.70 [+41.71, +93.68] | +67.70 [+44.03, +91.36] |
| `lag` | `rnr` | 24000 | +368.88 [+323.86, +413.91] | +368.88 [+334.65, +403.12] | +375.54 [+344.42, +406.67] | +375.54 [+349.39, +401.70] |
| `tilt` | `gto` | 24000 | +146.57 [+105.82, +187.31] | +146.57 [+110.92, +182.21] | +140.29 [+109.97, +170.61] | +140.29 [+111.95, +168.63] |
| `tilt` | `rnr` | 24000 | +597.50 [+547.80, +647.20] | +597.50 [+556.58, +638.42] | +606.44 [+571.28, +641.61] | +606.44 [+575.26, +637.62] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 2.72x | 2.04x | 3.85x | 3.72 | 71.02 | 0 (—) | +25.3 / -28.9 | 280.1 |
| `self_play` | `rnr` | 2.83x | 2.10x | 4.11x | 4.06 | 72.71 | 554 (1.0%) | +24.6 / -28.4 | 271.7 |
| `calling_station` | `gto` | 1.53x | 1.83x | 2.46x | 5.30 | 73.59 | 0 (—) | +45.7 / -18.4 | 290.8 |
| `calling_station` | `rnr` | 1.72x | 1.74x | 2.57x | 5.64 | 84.52 | 76936 (94.5%) | +572.3 / +338.6 | 284.1 |
| `nit` | `gto` | 1.33x | 2.07x | 2.52x | 0.02 | 50.31 | 0 (—) | +43.3 / +10.1 | 2089.3 |
| `nit` | `rnr` | 1.38x | 2.12x | 2.66x | 0.16 | 58.21 | 17261 (69.3%) | +42.0 / +5.7 | 1784.0 |
| `random` | `gto` | 1.13x | 1.84x | 1.88x | 0.03 | 37.87 | 0 (—) | +503.1 / +944.4 | 1266.5 |
| `random` | `rnr` | 1.13x | 1.87x | 1.91x | 0.19 | 38.12 | 28693 (63.5%) | +746.0 / +961.6 | 1103.4 |
| `tag` | `gto` | 1.43x | 1.91x | 2.39x | 3.62 | 72.18 | 0 (—) | +40.6 / +12.5 | 567.1 |
| `tag` | `rnr` | 1.59x | 2.01x | 2.65x | 4.37 | 85.46 | 40691 (77.7%) | +184.3 / +124.9 | 558.6 |
| `lag` | `gto` | 1.39x | 1.86x | 2.25x | 3.72 | 71.09 | 0 (—) | +87.0 / +31.2 | 439.7 |
| `lag` | `rnr` | 1.73x | 2.09x | 2.96x | 5.03 | 83.70 | 62538 (90.7%) | +370.4 / +367.4 | 444.8 |
| `tilt` | `gto` | 1.31x | 1.81x | 2.07x | 3.65 | 69.75 | 0 (—) | +153.0 / +140.1 | 435.4 |
| `tilt` | `rnr` | 1.48x | 2.00x | 2.54x | 4.91 | 74.39 | 68559 (93.2%) | +535.9 / +659.1 | 453.2 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | -0.11 [-6.11, +5.90] | -0.97 [-5.98, +4.05] |
| `calling_station` | 12000 | +441.72 [+412.42, +471.03] | +447.51 [+422.53, +472.49] |
| `nit` | 12000 | -2.83 [-12.81, +7.15] | -1.63 [-9.85, +6.58] |
| `random` | 12000 | +130.02 [+70.84, +189.19] | +118.52 [+72.81, +164.23] |
| `tag` | 12000 | +128.02 [+103.70, +152.33] | +141.41 [+121.55, +161.28] |
| `lag` | 12000 | +309.79 [+273.67, +345.91] | +307.85 [+278.68, +337.02] |
| `tilt` | 12000 | +450.93 [+409.13, +492.73] | +466.15 [+432.08, +500.22] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 22.3% | 11724/2658/2620/6998 | 0.260% | preflop_lookup=23626, dcfr_flop_solver=14396, dcfr_turn_solver=10657, dcfr_river_solver=7375 | — |
| `self_play` | `rnr` | 22.4% | 11729/2617/2633/7021 | 0.260% | preflop_lookup=23642, dcfr_flop_solver=14363, dcfr_turn_solver=10701, dcfr_river_solver=7380 | GTO_Reg:16 (conf=1.00; drift=none) |
| `calling_station` | `gto` | 54.8% | 3463/2443/2490/15604 | 0.442% | preflop_lookup=24881, dcfr_flop_solver=23568, dcfr_turn_solver=20131, dcfr_river_solver=16701 | — |
| `calling_station` | `rnr` | 51.0% | 4208/2088/2901/14803 | 0.223% | preflop_lookup=24832, dcfr_flop_solver=22336, dcfr_turn_solver=19133, dcfr_river_solver=15138 | Loose_Passive:16 (conf=1.00; drift=none) |
| `nit` | `gto` | 5.7% | 20518/911/711/1860 | 0.400% | preflop_lookup=15538, dcfr_flop_solver=4411, dcfr_turn_solver=2985, dcfr_river_solver=1930 | — |
| `nit` | `rnr` | 5.8% | 20505/878/759/1858 | 0.359% | preflop_lookup=15552, dcfr_flop_solver=4426, dcfr_turn_solver=3039, dcfr_river_solver=1884 | Nit:16 (conf=1.00; drift=none) |
| `random` | `gto` | 14.6% | 12706/4679/2080/4535 | 0.337% | preflop_lookup=23726, dcfr_flop_solver=13154, dcfr_turn_solver=6096, dcfr_river_solver=3037 | — |
| `random` | `rnr` | 14.6% | 12764/4734/2076/4426 | 0.285% | preflop_lookup=23589, dcfr_flop_solver=13116, dcfr_turn_solver=5827, dcfr_river_solver=2683 | TAG:16 (conf=1.00; drift=none) |
| `tag` | `gto` | 21.0% | 12324/2516/2358/6802 | 0.368% | preflop_lookup=21498, dcfr_flop_solver=14758, dcfr_turn_solver=10951, dcfr_river_solver=7369 | — |
| `tag` | `rnr` | 19.7% | 12391/2694/2525/6390 | 0.278% | preflop_lookup=21518, dcfr_flop_solver=14666, dcfr_turn_solver=10021, dcfr_river_solver=6159 | Loose_Passive:4, TAG:12 (conf=0.93; drift=none) |
| `lag` | `gto` | 24.1% | 6981/4452/4101/8466 | 0.294% | preflop_lookup=25949, dcfr_flop_solver=22406, dcfr_turn_solver=15597, dcfr_river_solver=9276 | — |
| `lag` | `rnr` | 24.6% | 7249/4410/4168/8173 | 0.233% | preflop_lookup=25668, dcfr_flop_solver=22572, dcfr_turn_solver=13565, dcfr_river_solver=7112 | LAG:16 (conf=1.00; drift=none) |
| `tilt` | `gto` | 24.8% | 5579/5207/4505/8709 | 0.235% | preflop_lookup=27800, dcfr_flop_solver=25096, dcfr_turn_solver=16794, dcfr_river_solver=9382 | — |
| `tilt` | `rnr` | 25.2% | 6042/4965/4752/8241 | 0.135% | preflop_lookup=27616, dcfr_flop_solver=25008, dcfr_turn_solver=14343, dcfr_river_solver=6593 | Maniac:16 (conf=1.00; drift=tilt_aggression_spike:2) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 76.8% | 52.3% | 15.5% | 47.1% | 28.7% | 36.3% | 43.9% | 22.6% |
| `calling_station` | 97.6% | 8.6% | 8.3% | 0.0% | 28.9% | 0.1% | 61.9% | 19.9% |
| `nit` | 20.6% | 9.0% | 9.0% | 8.7% | 49.4% | 10.1% | 39.5% | 38.0% |
| `random` | 66.8% | 33.5% | 32.8% | 43.0% | 49.3% | 42.9% | 31.2% | 37.7% |
| `tag` | 61.9% | 16.8% | 16.7% | 11.7% | 49.6% | 4.9% | 40.7% | 37.3% |
| `lag` | 88.9% | 25.2% | 24.3% | 0.8% | 61.0% | 13.8% | 35.3% | 47.3% |
| `tilt` | 97.6% | 31.9% | 31.8% | 0.1% | 70.2% | 7.5% | 33.7% | 56.0% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | +3.1 | +11.9 | -21.6 | -4.5 | 11.57 | 86.01 |
| `self_play` | `rnr` | +1.6 | +8.8 | -7.0 | -9.3 | 12.03 | 87.93 |
| `calling_station` | `gto` | -80.3 | -108.8 | -446.7 | +119.3 | 14.94 | 88.38 |
| `calling_station` | `rnr` | -76.3 | -73.7 | -233.8 | +817.3 | 15.82 | 101.88 |
| `nit` | `gto` | +39.9 | -135.5 | -419.5 | +153.9 | 6.69 | 79.08 |
| `nit` | `rnr` | +39.2 | -123.6 | -390.2 | +131.9 | 7.50 | 90.92 |
| `random` | `gto` | +167.4 | +1521.3 | +802.8 | +1399.5 | 6.03 | 75.91 |
| `random` | `rnr` | +167.3 | +1713.7 | +1224.7 | +1652.8 | 6.88 | 88.20 |
| `tag` | `gto` | -4.0 | -136.1 | -468.5 | +333.9 | 11.76 | 91.47 |
| `tag` | `rnr` | -1.5 | -100.7 | -306.3 | +818.8 | 12.15 | 103.16 |
| `lag` | `gto` | -79.1 | -145.8 | -522.2 | +586.8 | 11.38 | 85.26 |
| `lag` | `rnr` | -75.5 | -49.4 | -345.7 | +1372.6 | 11.79 | 99.85 |
| `tilt` | `gto` | -151.3 | -195.1 | -643.6 | +933.1 | 10.71 | 83.98 |
| `tilt` | `rnr` | -129.8 | -107.7 | -419.6 | +2168.1 | 10.74 | 97.94 |

## 6. Findings & Anomalies Contradicting Poker Expectations

- **[MEDIUM]** `must_beat_weak_baseline` (`calling_station` / `gto`): GTO arm does not significantly beat calling_station (+8.54 bb/100, AIVAT+dup 95% CI [-10.51, +27.59]).

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1798115317).*
