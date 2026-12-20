# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-all\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.0 --rake-cap-bb 0.0 --json-out reports/benchmark_results_wave2.json --md-out reports/track_c_benchmarks_wave2.md`
- **Total wall-clock time**: 231.4s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=0.00% (cap=0.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | -8.85 [-28.19, +10.49] | -8.85 [-20.30, +2.59] | +0.09 [-12.98, +13.17] | +0.09 [-9.09, +9.27] |
| `self_play` | `rnr` | 24000 | -10.37 [-29.61, +8.87] | -10.37 [-21.73, +0.99] | -0.19 [-13.18, +12.79] | -0.19 [-9.32, +8.93] |
| `calling_station` | `gto` | 24000 | +30.75 [-0.43, +61.94] | +30.75 [+5.29, +56.22] | +30.62 [+7.46, +53.78] | +30.62 [+10.30, +50.94] |
| `calling_station` | `rnr` | 24000 | +216.00 [+182.73, +249.26] | +216.00 [+190.54, +241.45] | +221.88 [+197.18, +246.59] | +221.88 [+201.47, +242.29] |
| `nit` | `gto` | 24000 | +31.25 [+15.10, +47.41] | +31.25 [+17.50, +45.01] | +28.99 [+17.91, +40.08] | +28.99 [+19.25, +38.73] |
| `nit` | `rnr` | 24000 | +30.21 [+14.31, +46.11] | +30.21 [+16.46, +43.96] | +30.44 [+19.32, +41.55] | +30.44 [+20.61, +40.27] |
| `random` | `gto` | 24000 | +720.90 [+672.50, +769.30] | +720.90 [+675.54, +766.27] | +733.20 [+698.20, +768.21] | +733.20 [+698.79, +767.61] |
| `random` | `rnr` | 24000 | +745.34 [+696.33, +794.35] | +745.34 [+699.43, +791.24] | +723.43 [+687.81, +759.04] | +723.43 [+688.34, +758.52] |
| `tag` | `gto` | 24000 | +29.59 [+1.27, +57.92] | +29.59 [+5.93, +53.26] | +37.36 [+17.15, +57.58] | +37.36 [+19.30, +55.43] |
| `tag` | `rnr` | 24000 | +166.52 [+136.05, +197.00] | +166.52 [+142.49, +190.56] | +171.99 [+150.64, +193.33] | +171.99 [+153.45, +190.52] |
| `lag` | `gto` | 24000 | +110.90 [+74.26, +147.54] | +110.90 [+79.99, +141.82] | +110.03 [+83.49, +136.58] | +110.03 [+86.08, +133.99] |
| `lag` | `rnr` | 24000 | +361.78 [+317.87, +405.69] | +361.78 [+327.87, +395.69] | +362.33 [+332.22, +392.44] | +362.33 [+336.96, +387.71] |
| `tilt` | `gto` | 24000 | +209.01 [+167.35, +250.67] | +209.01 [+172.70, +245.32] | +212.81 [+181.72, +243.91] | +212.81 [+184.16, +241.47] |
| `tilt` | `rnr` | 24000 | +554.55 [+506.66, +602.44] | +554.55 [+515.10, +594.00] | +549.74 [+515.79, +583.70] | +549.74 [+519.51, +579.98] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 2.85x | 2.19x | 4.44x | 3.21 | 9.90 | 0 (—) | +9.7 / -27.4 | 951.1 |
| `self_play` | `rnr` | 2.87x | 2.19x | 4.45x | 3.49 | 10.08 | 186 (0.3%) | +6.5 / -27.3 | 918.8 |
| `calling_station` | `gto` | 1.50x | 1.81x | 2.35x | 4.03 | 10.17 | 0 (—) | +64.5 / -3.0 | 984.1 |
| `calling_station` | `rnr` | 1.71x | 1.81x | 2.66x | 5.19 | 12.03 | 76692 (93.2%) | +312.9 / +119.1 | 822.9 |
| `nit` | `gto` | 1.38x | 2.12x | 2.75x | 0.01 | 7.68 | 0 (—) | +42.1 / +20.4 | 6429.8 |
| `nit` | `rnr` | 1.34x | 2.05x | 2.62x | 0.13 | 8.57 | 16627 (67.1%) | +38.9 / +21.5 | 5363.2 |
| `random` | `gto` | 1.14x | 1.91x | 1.98x | 0.02 | 6.95 | 0 (—) | +507.2 / +934.6 | 3475.5 |
| `random` | `rnr` | 1.14x | 1.89x | 1.95x | 0.18 | 8.08 | 24112 (52.1%) | +609.8 / +880.9 | 2618.4 |
| `tag` | `gto` | 1.43x | 1.96x | 2.46x | 2.85 | 9.66 | 0 (—) | +52.0 / +7.2 | 1966.7 |
| `tag` | `rnr` | 1.61x | 2.04x | 2.70x | 3.69 | 10.57 | 40632 (77.2%) | +187.7 / +145.4 | 1658.0 |
| `lag` | `gto` | 1.40x | 1.91x | 2.34x | 2.91 | 9.29 | 0 (—) | +136.8 / +85.0 | 1443.7 |
| `lag` | `rnr` | 1.68x | 2.13x | 3.00x | 4.23 | 10.60 | 62018 (89.6%) | +327.5 / +396.0 | 1215.7 |
| `tilt` | `gto` | 1.32x | 1.80x | 2.11x | 2.87 | 9.23 | 0 (—) | +206.6 / +211.4 | 1345.8 |
| `tilt` | `rnr` | 1.47x | 1.99x | 2.51x | 4.16 | 10.36 | 68399 (91.8%) | +538.1 / +571.0 | 1152.8 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | -1.52 [-5.24, +2.21] | -0.28 [-3.02, +2.45] |
| `calling_station` | 12000 | +185.24 [+158.92, +211.56] | +191.26 [+168.96, +213.56] |
| `nit` | 12000 | -1.04 [-10.43, +8.34] | +1.44 [-6.11, +9.00] |
| `random` | 12000 | +24.43 [-32.80, +81.67] | -9.78 [-53.11, +33.55] |
| `tag` | 12000 | +136.93 [+113.39, +160.47] | +134.62 [+115.59, +153.66] |
| `lag` | 12000 | +250.88 [+214.87, +286.89] | +252.30 [+224.06, +280.54] |
| `tilt` | 12000 | +345.54 [+305.40, +385.68] | +336.93 [+304.44, +369.42] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 25.0% | 11747/2597/2050/7606 | 0.266% | preflop_lookup=23605, dcfr_flop_solver=14396, dcfr_turn_solver=10540, dcfr_river_solver=7845 | — |
| `self_play` | `rnr` | 24.9% | 11751/2619/2041/7589 | 0.266% | preflop_lookup=23599, dcfr_flop_solver=14391, dcfr_turn_solver=10511, dcfr_river_solver=7833 | GTO_Reg:16 (conf=1.00; drift=none) |
| `calling_station` | `gto` | 55.2% | 3450/2442/2319/15789 | 0.436% | preflop_lookup=24879, dcfr_flop_solver=23513, dcfr_turn_solver=20127, dcfr_river_solver=16835 | — |
| `calling_station` | `rnr` | 52.8% | 4142/2220/2337/15301 | 0.344% | preflop_lookup=24817, dcfr_flop_solver=22478, dcfr_turn_solver=19053, dcfr_river_solver=15919 | Loose_Passive:16 (conf=1.00; drift=none) |
| `nit` | `gto` | 5.8% | 20526/874/686/1914 | 0.379% | preflop_lookup=15558, dcfr_flop_solver=4388, dcfr_turn_solver=3012, dcfr_river_solver=1969 | — |
| `nit` | `rnr` | 5.7% | 20540/926/680/1854 | 0.407% | preflop_lookup=15573, dcfr_flop_solver=4385, dcfr_turn_solver=2963, dcfr_river_solver=1857 | Nit:16 (conf=1.00; drift=none) |
| `random` | `gto` | 14.6% | 12755/4666/2034/4545 | 0.296% | preflop_lookup=23663, dcfr_flop_solver=13117, dcfr_turn_solver=6037, dcfr_river_solver=3089 | — |
| `random` | `rnr` | 15.2% | 12892/4464/1965/4679 | 0.255% | preflop_lookup=23566, dcfr_flop_solver=13080, dcfr_turn_solver=6268, dcfr_river_solver=3368 | TAG:16 (conf=1.00; drift=none) |
| `tag` | `gto` | 21.4% | 12386/2522/2168/6924 | 0.360% | preflop_lookup=21499, dcfr_flop_solver=14723, dcfr_turn_solver=10782, dcfr_river_solver=7394 | — |
| `tag` | `rnr` | 20.3% | 12363/2671/2377/6589 | 0.293% | preflop_lookup=21511, dcfr_flop_solver=14693, dcfr_turn_solver=9973, dcfr_river_solver=6455 | Loose_Passive:3, TAG:13 (conf=0.89; drift=none) |
| `lag` | `gto` | 24.8% | 6997/4515/3871/8617 | 0.294% | preflop_lookup=25863, dcfr_flop_solver=22379, dcfr_turn_solver=15461, dcfr_river_solver=9154 | — |
| `lag` | `rnr` | 25.0% | 7271/4368/4023/8338 | 0.257% | preflop_lookup=25796, dcfr_flop_solver=22469, dcfr_turn_solver=13610, dcfr_river_solver=7340 | LAG:16 (conf=1.00; drift=none) |
| `tilt` | `gto` | 25.4% | 5581/5234/4281/8904 | 0.240% | preflop_lookup=27823, dcfr_flop_solver=25134, dcfr_turn_solver=16663, dcfr_river_solver=9449 | — |
| `tilt` | `rnr` | 26.0% | 5948/4937/4343/8772 | 0.205% | preflop_lookup=27622, dcfr_flop_solver=24792, dcfr_turn_solver=14471, dcfr_river_solver=7657 | Maniac:16 (conf=1.00; drift=gear_shift:1, tilt_aggression_spike:3) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 76.7% | 52.1% | 15.2% | 46.8% | 28.8% | 35.5% | 48.8% | 21.3% |
| `calling_station` | 97.6% | 8.6% | 8.1% | 0.0% | 28.9% | 0.2% | 63.8% | 20.6% |
| `nit` | 20.5% | 9.1% | 9.2% | 8.0% | 49.9% | 12.8% | 39.5% | 38.3% |
| `random` | 66.9% | 33.6% | 33.3% | 46.2% | 49.6% | 42.1% | 33.0% | 39.7% |
| `tag` | 62.0% | 16.7% | 16.8% | 9.8% | 49.6% | 5.1% | 41.8% | 37.5% |
| `lag` | 88.9% | 25.6% | 25.4% | 0.9% | 60.4% | 13.0% | 35.8% | 47.6% |
| `tilt` | 97.6% | 31.7% | 31.1% | 0.0% | 69.8% | 6.0% | 34.6% | 55.4% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | +0.5 | +10.4 | -15.3 | +0.0 | 3.36 | 12.19 |
| `self_play` | `rnr` | +0.6 | +10.2 | -20.5 | +0.5 | 3.54 | 12.20 |
| `calling_station` | `gto` | -83.7 | -109.2 | -404.4 | +141.1 | 4.25 | 14.96 |
| `calling_station` | `rnr` | -79.4 | -74.7 | -309.2 | +427.6 | 5.23 | 14.33 |
| `nit` | `gto` | +39.8 | -134.6 | -346.3 | +121.9 | 2.02 | 10.75 |
| `nit` | `rnr` | +38.3 | -115.8 | -394.0 | +172.4 | 2.28 | 11.07 |
| `random` | `gto` | +168.3 | +1657.1 | +410.1 | +1514.7 | 2.14 | 10.07 |
| `random` | `rnr` | +194.7 | +1443.3 | +779.1 | +1470.0 | 2.76 | 12.10 |
| `tag` | `gto` | -4.9 | -141.6 | -409.4 | +318.0 | 3.30 | 11.63 |
| `tag` | `rnr` | -4.1 | -93.2 | -293.4 | +777.8 | 3.88 | 12.90 |
| `lag` | `gto` | -83.7 | -138.5 | -432.0 | +641.1 | 3.33 | 11.22 |
| `lag` | `rnr` | -81.2 | -56.6 | -316.4 | +1296.1 | 4.13 | 13.84 |
| `tilt` | `gto` | -144.4 | -193.8 | -573.6 | +1053.8 | 3.32 | 12.37 |
| `tilt` | `rnr` | -135.1 | -115.8 | -401.1 | +1859.4 | 4.11 | 13.72 |

## 6. Findings & Anomalies Contradicting Poker Expectations

No automated anomalies detected across all sanity and baseline expectation checks.

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1797801752).*
