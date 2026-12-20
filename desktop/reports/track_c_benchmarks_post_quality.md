# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-all\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.0 --rake-cap-bb 0.0 --json-out reports/benchmark_results_post_quality.json --md-out reports/track_c_benchmarks_post_quality.md`
- **Total wall-clock time**: 1318.4s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=0.00% (cap=0.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | -8.81 [-28.15, +10.53] | -8.81 [-20.25, +2.64] | +0.13 [-12.94, +13.21] | +0.13 [-9.05, +9.31] |
| `self_play` | `rnr` | 24000 | -10.33 [-29.56, +8.91] | -10.33 [-21.69, +1.03] | -0.15 [-13.14, +12.84] | -0.15 [-9.28, +8.97] |
| `calling_station` | `gto` | 24000 | +32.24 [+0.98, +63.50] | +32.24 [+6.69, +57.80] | +30.74 [+7.54, +53.94] | +30.74 [+10.30, +51.18] |
| `calling_station` | `rnr` | 24000 | +126.65 [+95.72, +157.59] | +126.65 [+101.69, +151.62] | +127.04 [+103.59, +150.50] | +127.04 [+106.80, +147.28] |
| `nit` | `gto` | 24000 | +31.27 [+15.11, +47.42] | +31.27 [+17.52, +45.02] | +29.01 [+17.93, +40.09] | +29.01 [+19.27, +38.74] |
| `nit` | `rnr` | 24000 | +28.01 [+11.85, +44.18] | +28.01 [+14.36, +41.67] | +27.99 [+16.72, +39.27] | +27.99 [+18.14, +37.84] |
| `random` | `gto` | 24000 | +716.63 [+667.85, +765.41] | +716.63 [+670.93, +762.33] | +726.51 [+691.30, +761.71] | +726.51 [+691.96, +761.05] |
| `random` | `rnr` | 24000 | +676.41 [+628.04, +724.78] | +676.41 [+630.96, +721.85] | +700.27 [+664.94, +735.61] | +700.27 [+665.39, +735.16] |
| `tag` | `gto` | 24000 | +31.09 [+2.62, +59.57] | +31.09 [+7.26, +54.93] | +38.18 [+17.83, +58.53] | +38.18 [+19.96, +56.39] |
| `tag` | `rnr` | 24000 | +90.87 [+61.38, +120.36] | +90.87 [+66.81, +114.94] | +91.70 [+70.40, +113.00] | +91.70 [+73.11, +110.28] |
| `lag` | `gto` | 24000 | +106.00 [+69.47, +142.53] | +106.00 [+75.10, +136.91] | +109.11 [+82.57, +135.64] | +109.11 [+85.10, +133.11] |
| `lag` | `rnr` | 24000 | +174.38 [+136.93, +211.82] | +174.38 [+142.95, +205.80] | +170.12 [+142.86, +197.37] | +170.12 [+145.85, +194.38] |
| `tilt` | `gto` | 24000 | +211.00 [+169.11, +252.88] | +211.00 [+174.52, +247.47] | +213.39 [+182.14, +244.64] | +213.39 [+184.65, +242.13] |
| `tilt` | `rnr` | 24000 | +259.93 [+217.44, +302.41] | +259.93 [+223.09, +296.76] | +262.36 [+230.76, +293.96] | +262.36 [+233.44, +291.28] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 2.85x | 2.19x | 4.44x | 16.44 | 89.09 | 0 (—) | +9.7 / -27.3 | 139.9 |
| `self_play` | `rnr` | 2.87x | 2.19x | 4.44x | 16.34 | 90.72 | 369 (0.7%) | +6.5 / -27.2 | 145.7 |
| `calling_station` | `gto` | 1.50x | 1.81x | 2.34x | 26.38 | 91.84 | 0 (—) | +65.3 / -0.8 | 151.6 |
| `calling_station` | `rnr` | 1.54x | 1.74x | 2.34x | 22.34 | 91.64 | 79286 (95.4%) | +155.1 / +98.2 | 157.6 |
| `nit` | `gto` | 1.38x | 2.12x | 2.75x | 0.02 | 51.85 | 0 (—) | +42.1 / +20.4 | 1099.0 |
| `nit` | `rnr` | 1.40x | 2.06x | 2.69x | 0.13 | 51.89 | 19496 (78.4%) | +37.3 / +18.7 | 1074.7 |
| `random` | `gto` | 1.14x | 1.92x | 1.99x | 0.02 | 45.47 | 0 (—) | +509.2 / +924.1 | 623.8 |
| `random` | `rnr` | 1.13x | 1.87x | 1.92x | 0.15 | 46.90 | 35247 (76.7%) | +473.6 / +879.2 | 597.3 |
| `tag` | `gto` | 1.43x | 1.96x | 2.44x | 15.17 | 88.58 | 0 (—) | +52.1 / +10.1 | 305.6 |
| `tag` | `rnr` | 1.50x | 1.92x | 2.52x | 15.41 | 83.92 | 44221 (81.7%) | +109.8 / +71.9 | 327.4 |
| `lag` | `gto` | 1.40x | 1.89x | 2.31x | 15.27 | 74.99 | 0 (—) | +128.2 / +83.8 | 243.6 |
| `lag` | `rnr` | 1.42x | 1.89x | 2.38x | 15.82 | 54.82 | 68610 (94.7%) | +189.3 / +159.5 | 255.1 |
| `tilt` | `gto` | 1.32x | 1.80x | 2.12x | 14.80 | 61.24 | 0 (—) | +208.6 / +213.4 | 233.2 |
| `tilt` | `rnr` | 1.33x | 1.81x | 2.16x | 15.65 | 55.66 | 74644 (95.8%) | +261.5 / +258.4 | 238.0 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | -1.52 [-5.24, +2.21] | -0.28 [-3.02, +2.45] |
| `calling_station` | 12000 | +94.41 [+71.66, +117.17] | +96.30 [+77.25, +115.36] |
| `nit` | 12000 | -3.25 [-12.26, +5.75] | -1.02 [-8.34, +6.31] |
| `random` | 12000 | -40.22 [-96.85, +16.40] | -26.23 [-69.30, +16.84] |
| `tag` | 12000 | +59.78 [+39.50, +80.06] | +53.52 [+37.08, +69.96] |
| `lag` | 12000 | +68.38 [+38.97, +97.78] | +61.01 [+36.80, +85.22] |
| `tilt` | 12000 | +48.93 [+15.04, +82.83] | +48.97 [+20.96, +76.99] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 25.0% | 11747/2597/2050/7606 | 0.266% | preflop_lookup=23605, dcfr_flop_solver=14396, dcfr_turn_solver=10540, dcfr_river_solver=7845 | — |
| `self_play` | `rnr` | 24.9% | 11751/2619/2041/7589 | 0.266% | preflop_lookup=23599, dcfr_flop_solver=14391, dcfr_turn_solver=10511, dcfr_river_solver=7833 | GTO_Reg:16 (conf=1.00; drift=none) |
| `calling_station` | `gto` | 55.0% | 3451/2424/2340/15785 | 0.437% | preflop_lookup=24886, dcfr_flop_solver=23510, dcfr_turn_solver=20163, dcfr_river_solver=16843 | — |
| `calling_station` | `rnr` | 52.5% | 4082/2411/2333/15174 | 0.335% | preflop_lookup=24794, dcfr_flop_solver=22733, dcfr_turn_solver=19415, dcfr_river_solver=16144 | Loose_Passive:16 (conf=1.00; drift=none) |
| `nit` | `gto` | 5.8% | 20526/874/686/1914 | 0.383% | preflop_lookup=15558, dcfr_flop_solver=4388, dcfr_turn_solver=3012, dcfr_river_solver=1969 | — |
| `nit` | `rnr` | 5.8% | 20510/890/712/1888 | 0.378% | preflop_lookup=15546, dcfr_flop_solver=4394, dcfr_turn_solver=3047, dcfr_river_solver=1890 | Nit:16 (conf=1.00; drift=none) |
| `random` | `gto` | 14.8% | 12725/4658/2008/4609 | 0.299% | preflop_lookup=23690, dcfr_flop_solver=13098, dcfr_turn_solver=6021, dcfr_river_solver=3139 | — |
| `random` | `rnr` | 14.9% | 12939/4522/1950/4589 | 0.262% | preflop_lookup=23587, dcfr_flop_solver=12988, dcfr_turn_solver=6131, dcfr_river_solver=3264 | TAG:16 (conf=1.00; drift=none) |
| `tag` | `gto` | 21.4% | 12374/2530/2159/6937 | 0.359% | preflop_lookup=21501, dcfr_flop_solver=14732, dcfr_turn_solver=10782, dcfr_river_solver=7403 | — |
| `tag` | `rnr` | 20.6% | 12364/2564/2301/6771 | 0.290% | preflop_lookup=21462, dcfr_flop_solver=14960, dcfr_turn_solver=10749, dcfr_river_solver=6954 | Loose_Passive:4, TAG:12 (conf=0.90; drift=none) |
| `lag` | `gto` | 24.7% | 6993/4492/3878/8637 | 0.294% | preflop_lookup=25858, dcfr_flop_solver=22385, dcfr_turn_solver=15514, dcfr_river_solver=9227 | — |
| `lag` | `rnr` | 23.5% | 7267/4677/3797/8259 | 0.230% | preflop_lookup=25774, dcfr_flop_solver=23032, dcfr_turn_solver=15012, dcfr_river_solver=8638 | LAG:4, Maniac:12 (conf=0.92; drift=none) |
| `tilt` | `gto` | 25.3% | 5555/5248/4315/8882 | 0.236% | preflop_lookup=27818, dcfr_flop_solver=25141, dcfr_turn_solver=16706, dcfr_river_solver=9399 | — |
| `tilt` | `rnr` | 24.4% | 5972/5304/4234/8490 | 0.194% | preflop_lookup=27632, dcfr_flop_solver=25476, dcfr_turn_solver=16088, dcfr_river_solver=8685 | Maniac:16 (conf=1.00; drift=tilt_aggression_spike:1) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 76.7% | 52.1% | 15.2% | 46.8% | 28.8% | 35.5% | 48.8% | 21.3% |
| `calling_station` | 97.6% | 8.6% | 8.0% | 0.0% | 28.4% | 0.0% | 63.3% | 21.4% |
| `nit` | 20.5% | 9.0% | 9.1% | 10.1% | 49.1% | 10.9% | 40.1% | 37.9% |
| `random` | 66.7% | 33.5% | 33.8% | 45.9% | 49.6% | 43.1% | 32.4% | 39.6% |
| `tag` | 62.0% | 16.7% | 16.4% | 11.0% | 49.6% | 3.2% | 42.6% | 38.9% |
| `lag` | 89.0% | 25.4% | 25.0% | 0.9% | 61.1% | 8.3% | 33.8% | 51.0% |
| `tilt` | 97.6% | 31.7% | 31.3% | 0.0% | 70.3% | 1.8% | 32.5% | 57.7% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | +0.5 | +10.4 | -15.3 | +0.2 | 23.50 | 107.75 |
| `self_play` | `rnr` | +0.6 | +10.2 | -20.5 | +0.6 | 22.40 | 100.41 |
| `calling_station` | `gto` | -86.7 | -106.7 | -399.8 | +141.3 | 29.03 | 108.77 |
| `calling_station` | `rnr` | -70.1 | -97.8 | -390.8 | +295.4 | 28.37 | 101.83 |
| `nit` | `gto` | +39.8 | -134.6 | -346.2 | +122.1 | 12.86 | 94.00 |
| `nit` | `rnr` | +40.0 | -123.1 | -339.1 | +106.9 | 13.01 | 94.83 |
| `random` | `gto` | +173.3 | +1632.4 | +510.9 | +1432.1 | 12.70 | 89.35 |
| `random` | `rnr` | +172.1 | +1440.7 | +642.2 | +1484.6 | 13.09 | 91.84 |
| `tag` | `gto` | -4.7 | -139.7 | -404.9 | +317.4 | 21.97 | 102.35 |
| `tag` | `rnr` | -3.0 | -119.3 | -376.2 | +503.5 | 20.81 | 96.77 |
| `lag` | `gto` | -82.9 | -139.1 | -426.6 | +634.2 | 20.88 | 95.17 |
| `lag` | `rnr` | -78.3 | -133.9 | -377.9 | +812.8 | 19.89 | 95.43 |
| `tilt` | `gto` | -148.0 | -192.9 | -565.9 | +1058.0 | 19.84 | 94.61 |
| `tilt` | `rnr` | -129.5 | -185.0 | -544.6 | +1220.0 | 19.94 | 95.79 |

## 6. Findings & Anomalies Contradicting Poker Expectations

No automated anomalies detected across all sanity and baseline expectation checks.

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1797796507).*
