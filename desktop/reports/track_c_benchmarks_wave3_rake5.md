# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-all\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.05 --rake-cap-bb 2.0 --json-out reports/benchmark_results_wave3_rake5.json --md-out reports/track_c_benchmarks_wave3_rake5.md`
- **Total wall-clock time**: 664.9s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=5.00% (cap=2.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | -22.50 [-39.92, -5.08] | -22.50 [-33.92, -11.07] | -12.57 [-24.49, -0.65] | -12.57 [-21.37, -3.77] |
| `self_play` | `rnr` | 24000 | -19.90 [-37.48, -2.32] | -19.90 [-31.41, -8.40] | -10.54 [-22.55, +1.46] | -10.54 [-19.43, -1.65] |
| `calling_station` | `gto` | 24000 | -3.72 [-32.45, +25.01] | -3.72 [-27.57, +20.13] | -11.02 [-32.18, +10.15] | -11.02 [-29.85, +7.81] |
| `calling_station` | `rnr` | 24000 | +398.66 [+363.21, +434.11] | +398.66 [+370.88, +426.44] | +391.21 [+364.36, +418.07] | +391.21 [+368.48, +413.95] |
| `nit` | `gto` | 24000 | +20.08 [+5.28, +34.88] | +20.08 [+7.49, +32.67] | +21.93 [+11.92, +31.94] | +21.93 [+12.76, +31.10] |
| `nit` | `rnr` | 24000 | +19.87 [+4.88, +34.85] | +19.87 [+6.92, +32.82] | +23.11 [+12.83, +33.40] | +23.11 [+13.77, +32.46] |
| `random` | `gto` | 24000 | +647.56 [+601.44, +693.67] | +647.56 [+604.19, +690.92] | +646.65 [+612.67, +680.63] | +646.65 [+613.14, +680.16] |
| `random` | `rnr` | 24000 | +705.24 [+658.57, +751.90] | +705.24 [+661.24, +749.23] | +682.85 [+648.41, +717.29] | +682.85 [+649.07, +716.63] |
| `tag` | `gto` | 24000 | -11.69 [-37.59, +14.22] | -11.69 [-33.30, +9.92] | -3.15 [-21.55, +15.24] | -3.15 [-19.75, +13.44] |
| `tag` | `rnr` | 24000 | +153.05 [+122.89, +183.21] | +153.05 [+128.80, +177.30] | +166.61 [+145.54, +187.68] | +166.61 [+147.99, +185.23] |
| `lag` | `gto` | 24000 | +57.12 [+23.03, +91.20] | +57.12 [+27.71, +86.52] | +62.65 [+37.93, +87.37] | +62.65 [+39.96, +85.34] |
| `lag` | `rnr` | 24000 | +318.75 [+276.57, +360.93] | +318.75 [+285.41, +352.10] | +326.78 [+297.89, +355.67] | +326.78 [+301.80, +351.76] |
| `tilt` | `gto` | 24000 | +131.20 [+92.33, +170.07] | +131.20 [+96.84, +165.56] | +126.97 [+98.15, +155.78] | +126.97 [+99.86, +154.07] |
| `tilt` | `rnr` | 24000 | +536.23 [+488.77, +583.70] | +536.23 [+496.79, +575.68] | +553.01 [+519.76, +586.27] | +553.01 [+523.20, +582.82] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 2.33x | 2.14x | 3.92x | 3.18 | 70.60 | 0 (—) | -5.5 / -39.5 | 331.9 |
| `self_play` | `rnr` | 2.34x | 2.15x | 3.91x | 3.44 | 71.11 | 452 (0.9%) | -1.4 / -38.5 | 322.9 |
| `calling_station` | `gto` | 1.45x | 1.84x | 2.33x | 5.26 | 73.54 | 0 (—) | +33.9 / -41.4 | 297.0 |
| `calling_station` | `rnr` | 1.63x | 1.74x | 2.43x | 5.67 | 85.33 | 75241 (95.0%) | +506.8 / +290.5 | 289.0 |
| `nit` | `gto` | 1.38x | 2.19x | 2.61x | 0.02 | 61.12 | 0 (—) | +26.7 / +13.4 | 1921.1 |
| `nit` | `rnr` | 1.34x | 2.12x | 2.57x | 0.16 | 58.81 | 17042 (70.0%) | +37.4 / +2.3 | 1758.5 |
| `random` | `gto` | 1.13x | 1.84x | 1.89x | 0.03 | 38.04 | 0 (—) | +468.8 / +826.3 | 1346.8 |
| `random` | `rnr` | 1.12x | 1.84x | 1.91x | 0.19 | 38.65 | 26540 (59.5%) | +607.0 / +803.5 | 1105.4 |
| `tag` | `gto` | 1.44x | 1.98x | 2.44x | 3.53 | 70.56 | 0 (—) | +0.9 / -24.3 | 609.3 |
| `tag` | `rnr` | 1.55x | 2.05x | 2.62x | 4.23 | 84.32 | 28979 (56.8%) | +171.8 / +134.3 | 592.9 |
| `lag` | `gto` | 1.34x | 1.90x | 2.26x | 3.68 | 70.69 | 0 (—) | +65.1 / +49.1 | 460.9 |
| `lag` | `rnr` | 1.60x | 2.13x | 2.85x | 4.97 | 84.36 | 61466 (92.5%) | +299.1 / +338.4 | 458.8 |
| `tilt` | `gto` | 1.28x | 1.82x | 2.06x | 3.63 | 70.34 | 0 (—) | +135.2 / +127.2 | 450.2 |
| `tilt` | `rnr` | 1.45x | 2.04x | 2.54x | 4.87 | 77.87 | 65937 (93.4%) | +493.1 / +579.3 | 473.9 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | +2.60 [-1.61, +6.80] | +2.03 [-1.14, +5.19] |
| `calling_station` | 12000 | +402.38 [+372.57, +432.19] | +402.23 [+377.16, +427.31] |
| `nit` | 12000 | -0.21 [-11.34, +10.92] | +1.18 [-7.93, +10.30] |
| `random` | 12000 | +57.68 [+1.68, +113.68] | +36.20 [-7.15, +79.54] |
| `tag` | 12000 | +164.74 [+140.40, +189.07] | +169.77 [+150.82, +188.72] |
| `lag` | 12000 | +261.64 [+226.33, +296.94] | +264.13 [+236.11, +292.15] |
| `tilt` | 12000 | +405.03 [+363.90, +446.16] | +426.05 [+392.74, +459.35] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 19.1% | 13597/2267/2259/5877 | 0.249% | preflop_lookup=23132, dcfr_flop_solver=12141, dcfr_turn_solver=8966, dcfr_river_solver=6104 | — |
| `self_play` | `rnr` | 19.1% | 13599/2283/2263/5855 | 0.249% | preflop_lookup=23147, dcfr_flop_solver=12147, dcfr_turn_solver=8944, dcfr_river_solver=6063 | GTO_Reg:16 (conf=1.00; drift=none) |
| `calling_station` | `gto` | 53.2% | 3992/2461/2379/15168 | 0.413% | preflop_lookup=24817, dcfr_flop_solver=22932, dcfr_turn_solver=19534, dcfr_river_solver=16302 | — |
| `calling_station` | `rnr` | 49.1% | 4878/2228/2750/14144 | 0.232% | preflop_lookup=24781, dcfr_flop_solver=21673, dcfr_turn_solver=18253, dcfr_river_solver=14485 | Loose_Passive:16 (conf=1.00; drift=none) |
| `nit` | `gto` | 5.4% | 20749/850/662/1739 | 0.376% | preflop_lookup=15483, dcfr_flop_solver=4109, dcfr_turn_solver=2784, dcfr_river_solver=1771 | — |
| `nit` | `rnr` | 5.4% | 20637/919/707/1737 | 0.351% | preflop_lookup=15520, dcfr_flop_solver=4242, dcfr_turn_solver=2807, dcfr_river_solver=1760 | Nit:16 (conf=1.00; drift=none) |
| `random` | `gto` | 13.6% | 13388/4473/1911/4228 | 0.312% | preflop_lookup=23506, dcfr_flop_solver=12470, dcfr_turn_solver=5686, dcfr_river_solver=2876 | — |
| `random` | `rnr` | 13.6% | 13396/4274/2146/4184 | 0.256% | preflop_lookup=23452, dcfr_flop_solver=12510, dcfr_turn_solver=5911, dcfr_river_solver=2710 | TAG:16 (conf=0.99; drift=tilt_aggression_spike:1) |
| `tag` | `gto` | 19.9% | 12768/2541/2204/6487 | 0.340% | preflop_lookup=21429, dcfr_flop_solver=14202, dcfr_turn_solver=10350, dcfr_river_solver=7012 | — |
| `tag` | `rnr` | 18.9% | 12769/2758/2389/6084 | 0.267% | preflop_lookup=21400, dcfr_flop_solver=14297, dcfr_turn_solver=9399, dcfr_river_solver=5885 | Loose_Passive:7, TAG:9 (conf=0.87; drift=none) |
| `lag` | `gto` | 22.8% | 7571/4579/3909/7941 | 0.279% | preflop_lookup=25744, dcfr_flop_solver=21688, dcfr_turn_solver=14772, dcfr_river_solver=8675 | — |
| `lag` | `rnr` | 22.9% | 8043/4379/3981/7597 | 0.240% | preflop_lookup=25600, dcfr_flop_solver=21458, dcfr_turn_solver=12760, dcfr_river_solver=6618 | LAG:14, Loose_Passive:1, Maniac:1 (conf=0.95; drift=none) |
| `tilt` | `gto` | 23.2% | 6260/5295/4277/8168 | 0.226% | preflop_lookup=27588, dcfr_flop_solver=24260, dcfr_turn_solver=15767, dcfr_river_solver=8854 | — |
| `tilt` | `rnr` | 23.8% | 6846/5033/4412/7709 | 0.141% | preflop_lookup=27348, dcfr_flop_solver=23893, dcfr_turn_solver=13231, dcfr_river_solver=6141 | Maniac:16 (conf=1.00; drift=tilt_aggression_spike:3) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 72.2% | 51.3% | 15.9% | 48.4% | 28.6% | 37.0% | 44.1% | 22.2% |
| `calling_station` | 97.6% | 8.6% | 8.4% | 0.0% | 29.1% | 0.0% | 61.7% | 19.7% |
| `nit` | 20.4% | 8.9% | 9.0% | 9.9% | 49.7% | 12.5% | 38.4% | 38.0% |
| `random` | 67.0% | 33.4% | 33.4% | 45.8% | 49.2% | 42.1% | 30.8% | 38.2% |
| `tag` | 61.9% | 16.6% | 16.4% | 8.4% | 50.1% | 5.1% | 40.3% | 37.4% |
| `lag` | 88.9% | 25.3% | 25.1% | 1.3% | 60.3% | 13.0% | 34.5% | 46.9% |
| `tilt` | 97.5% | 31.7% | 31.0% | 0.1% | 70.3% | 7.9% | 33.3% | 55.9% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | +1.8 | -12.3 | -21.7 | -42.4 | 10.83 | 85.09 |
| `self_play` | `rnr` | +1.5 | -12.2 | -24.8 | -32.3 | 11.20 | 89.16 |
| `calling_station` | `gto` | -73.4 | -103.9 | -390.2 | +79.9 | 14.90 | 86.78 |
| `calling_station` | `rnr` | -74.4 | -74.1 | -214.5 | +742.9 | 15.95 | 104.04 |
| `nit` | `gto` | +35.3 | -129.4 | -374.9 | +87.1 | 7.28 | 89.58 |
| `nit` | `rnr` | +38.9 | -121.9 | -369.2 | +71.7 | 7.64 | 97.93 |
| `random` | `gto` | +152.9 | +1354.4 | +619.4 | +1473.7 | 5.92 | 73.47 |
| `random` | `rnr` | +167.8 | +1254.6 | +1350.2 | +1405.7 | 6.93 | 87.94 |
| `tag` | `gto` | -7.7 | -133.1 | -449.7 | +208.5 | 11.18 | 85.15 |
| `tag` | `rnr` | -6.4 | -98.5 | -288.5 | +828.6 | 11.78 | 102.07 |
| `lag` | `gto` | -78.0 | -157.2 | -500.9 | +600.9 | 11.18 | 84.62 |
| `lag` | `rnr` | -77.7 | -73.8 | -289.5 | +1308.8 | 11.86 | 100.83 |
| `tilt` | `gto` | -135.8 | -196.2 | -604.9 | +921.1 | 10.71 | 86.62 |
| `tilt` | `rnr` | -119.4 | -112.2 | -368.2 | +2111.6 | 10.79 | 99.78 |

## 6. Findings & Anomalies Contradicting Poker Expectations

- **[HIGH]** `self_play_zero_ev` (`self_play` / `gto`): GTO self-play AIVAT+dup is -12.57 bb/100 (95% CI [-21.37, -3.77]), excluding 0.0 — indicates seat/symmetry bias or RNG correlation.
- **[HIGH]** `self_play_dup_zero_ev` (`self_play` / `gto`): GTO self-play duplicate-paired is -22.50 bb/100 (95% CI [-33.92, -11.07]), excluding 0.0.
- **[MEDIUM]** `must_beat_weak_baseline` (`calling_station` / `gto`): GTO arm does not significantly beat calling_station (-11.02 bb/100, AIVAT+dup 95% CI [-29.85, +7.81]).

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1798115982).*
