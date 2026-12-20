# Track C — Large-Scale HU Duplicate + AIVAT Benchmark Report

## 1. Run Configuration & Reproducibility

- **Command**: `C:\Users\pluka\.t3\projects\poketext\desktop\target-qc\release\poketext-bench.exe --deals-per-seed 750 --seeds 16 --seed-base 2026 --seed-stride 1000 --self-play-rnr --rake-pct 0.0 --rake-cap-bb 0.0 --json-out reports/benchmark_results.json --md-out reports/track_c_benchmarks.md`
- **Total wall-clock time**: 1288.7s
- **Parallelism**: 16 rayon threads (`--deals-per-seed 750`, `--seeds 16`, base seed `2026`, stride `1000`)
- **Seeds**: `2026, 3026, 4026, 5026, 6026, 7026, 8026, 9026, 10026, 11026, 12026, 13026, 14026, 15026, 16026, 17026`
- **Match rules**: HU NLHE 100bb stacks, SB=0.5bb / BB=1.0bb, duplicate deals, rake=0.00% (cap=0.0bb), AIVAT MC samples=120
- **Router / solver settings**: sampling=`mixed`, river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, equity_samples=100, solver_time_budget_ms=250ms, db_mode=`memory`
- **Baseline `heavy.rs` reference**: river_iters=100, turn_iters=80, flop_iters=60, flop_runouts=90, river_max_combos=70, postflop_max_combos=50, solver_time_budget_ms=250ms, equity_samples=100, aivat_mc_samples=120.

## 2. Main Results (bb/100 with 95% CIs)

| Opponent | Arm | Hands | Raw bb/100 (95% CI) | Duplicate bb/100 (95% CI) | AIVAT bb/100 (95% CI) | AIVAT+Dup bb/100 (95% CI) |
|---|---|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 24000 | +6.67 [-5.61, +18.96] | +6.67 [-0.20, +13.55] | +1.49 [-7.12, +10.11] | +1.49 [-4.19, +7.17] |
| `self_play` | `rnr` | 24000 | +6.25 [-5.92, +18.42] | +6.25 [-0.52, +13.02] | +4.70 [-3.79, +13.18] | +4.70 [-0.82, +10.22] |
| `calling_station` | `gto` | 24000 | +38.57 [+11.64, +65.50] | +38.57 [+15.47, +61.68] | +30.71 [+10.55, +50.87] | +30.71 [+12.39, +49.03] |
| `calling_station` | `rnr` | 24000 | +136.04 [+107.47, +164.62] | +136.04 [+111.75, +160.34] | +135.62 [+113.88, +157.35] | +135.62 [+116.14, +155.10] |
| `nit` | `gto` | 24000 | +24.79 [+11.86, +37.71] | +24.79 [+13.60, +35.97] | +24.30 [+15.37, +33.24] | +24.30 [+16.14, +32.47] |
| `nit` | `rnr` | 24000 | +27.59 [+14.56, +40.62] | +27.59 [+16.43, +38.75] | +26.28 [+17.27, +35.30] | +26.28 [+18.08, +34.48] |
| `random` | `gto` | 24000 | +522.00 [+483.90, +560.11] | +522.00 [+485.49, +558.52] | +504.78 [+476.79, +532.78] | +504.78 [+477.24, +532.32] |
| `random` | `rnr` | 24000 | +522.32 [+484.32, +560.31] | +522.32 [+485.63, +559.00] | +514.11 [+485.89, +542.33] | +514.11 [+486.19, +542.03] |
| `tag` | `gto` | 24000 | +34.55 [+10.48, +58.62] | +34.55 [+13.73, +55.37] | +42.57 [+24.91, +60.23] | +42.57 [+26.40, +58.75] |
| `tag` | `rnr` | 24000 | +53.94 [+29.92, +77.96] | +53.94 [+33.19, +74.68] | +63.57 [+45.82, +81.32] | +63.57 [+47.31, +79.83] |
| `lag` | `gto` | 24000 | +107.21 [+76.45, +137.96] | +107.21 [+79.85, +134.56] | +101.61 [+78.56, +124.67] | +101.61 [+80.11, +123.12] |
| `lag` | `rnr` | 24000 | +109.52 [+78.65, +140.39] | +109.52 [+82.17, +136.86] | +113.95 [+90.93, +136.96] | +113.95 [+92.50, +135.39] |
| `tilt` | `gto` | 24000 | +152.71 [+117.86, +187.55] | +152.71 [+120.73, +184.69] | +148.84 [+122.25, +175.43] | +148.84 [+123.50, +174.17] |
| `tilt` | `rnr` | 24000 | +178.68 [+143.34, +214.02] | +178.68 [+146.53, +210.83] | +176.28 [+149.46, +203.09] | +176.28 [+151.05, +201.50] |

## 3. Variance Reduction, Latency, Positional Splits & RNR Activations

| Opponent | Arm | VR (Dup) | VR (AIVAT) | VR (AIVAT+Dup) | Lat p50 (ms) | Lat p95 (ms) | RNR Activations (Rate) | BTN / BB (bb/100) | Speed (h/s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | 3.19x | 2.03x | 4.68x | 0.02 | 151.16 | 0 (—) | +19.2 / -5.8 | 113.7 |
| `self_play` | `rnr` | 3.23x | 2.06x | 4.86x | 0.54 | 78.05 | 10929 (31.1%) | +22.8 / -10.3 | 279.4 |
| `calling_station` | `gto` | 1.36x | 1.78x | 2.16x | 23.90 | 93.87 | 0 (—) | +63.5 / +13.6 | 150.6 |
| `calling_station` | `rnr` | 1.38x | 1.73x | 2.15x | 21.21 | 97.27 | 71510 (94.3%) | +198.6 / +73.4 | 151.2 |
| `nit` | `gto` | 1.34x | 2.09x | 2.51x | 0.01 | 56.75 | 0 (—) | +18.1 / +31.5 | 1205.2 |
| `nit` | `rnr` | 1.36x | 2.09x | 2.52x | 0.34 | 62.71 | 10753 (47.5%) | +21.7 / +33.5 | 1121.8 |
| `random` | `gto` | 1.09x | 1.85x | 1.91x | 0.02 | 55.71 | 0 (—) | +310.2 / +733.8 | 607.8 |
| `random` | `rnr` | 1.07x | 1.81x | 1.85x | 0.48 | 53.87 | 12902 (32.3%) | +313.3 / +731.3 | 596.5 |
| `tag` | `gto` | 1.34x | 1.86x | 2.21x | 7.93 | 59.93 | 0 (—) | +23.2 / +45.9 | 256.0 |
| `tag` | `rnr` | 1.34x | 1.83x | 2.18x | 12.56 | 92.77 | 36104 (75.1%) | +49.1 / +58.8 | 307.9 |
| `lag` | `gto` | 1.26x | 1.78x | 2.04x | 12.72 | 84.16 | 0 (—) | +115.6 / +98.8 | 267.4 |
| `lag` | `rnr` | 1.27x | 1.80x | 2.07x | 13.77 | 79.98 | 55945 (88.4%) | +98.3 / +120.7 | 257.9 |
| `tilt` | `gto` | 1.19x | 1.72x | 1.89x | 12.33 | 75.97 | 0 (—) | +147.4 / +158.0 | 260.9 |
| `tilt` | `rnr` | 1.21x | 1.74x | 1.96x | 13.86 | 80.99 | 61485 (90.4%) | +133.7 / +223.7 | 227.3 |

## 4. Paired Adaptive-RNR vs Pure-GTO Comparison (Matched Deals)

| Opponent | Matched Deals | Dup Δ (RNR − GTO) bb/100 (95% CI) | AIVAT+Dup Δ (RNR − GTO) bb/100 (95% CI) |
|---|---:|---:|---:|
| `self_play` | 12000 | -0.42 [-7.78, +6.93] | +3.20 [-2.56, +8.97] |
| `calling_station` | 12000 | +97.47 [+78.03, +116.91] | +104.91 [+88.32, +121.49] |
| `nit` | 12000 | +2.81 [-1.56, +7.17] | +1.98 [-1.61, +5.56] |
| `random` | 12000 | +0.31 [-31.55, +32.17] | +9.33 [-15.43, +34.09] |
| `tag` | 12000 | +19.39 [+2.94, +35.84] | +21.00 [+7.17, +34.83] |
| `lag` | 12000 | +2.31 [-21.96, +26.58] | +12.33 [-7.55, +32.21] |
| `tilt` | 12000 | +25.97 [-3.12, +55.06] | +27.44 [+3.35, +51.53] |

## 5. Tier Usage, Street Breakdown & Opponent Modeler Diagnostics

| Opponent | Arm | Showdown % | Streets (Pre/Flop/Turn/Riv) | Avg Postflop Exploit %pot | Tier Usage | RNR Dominant Archetypes (Drift Alerts) |
|---|---|---:|---|---:|---|---|
| `self_play` | `gto` | 11.7% | 18415/1115/898/3572 | 0.423% | preflop_lookup=19824, dcfr_flop_solver=6678, dcfr_turn_solver=4938, dcfr_river_solver=3716 | — |
| `self_play` | `rnr` | 11.5% | 18410/1130/922/3538 | 0.386% | preflop_lookup=19825, dcfr_flop_solver=6682, dcfr_turn_solver=4918, dcfr_river_solver=3671 | GTO_Reg:13, Nit:3 (conf=0.96; drift=tilt_aggression_spike:1) |
| `calling_station` | `gto` | 47.1% | 6543/1984/2043/13430 | 0.762% | preflop_lookup=24545, dcfr_flop_solver=20265, dcfr_turn_solver=17552, dcfr_river_solver=14579 | — |
| `calling_station` | `rnr` | 44.9% | 6802/2145/2085/12968 | 0.473% | preflop_lookup=24501, dcfr_flop_solver=20342, dcfr_turn_solver=17026, dcfr_river_solver=13982 | Loose_Passive:16 (conf=1.00; drift=tilt_aggression_spike:3) |
| `nit` | `gto` | 4.4% | 21340/665/552/1443 | 0.680% | preflop_lookup=15194, dcfr_flop_solver=3441, dcfr_turn_solver=2413, dcfr_river_solver=1531 | — |
| `nit` | `rnr` | 4.5% | 21338/650/544/1468 | 0.673% | preflop_lookup=15210, dcfr_flop_solver=3436, dcfr_turn_solver=2433, dcfr_river_solver=1565 | GTO_Reg:16 (conf=0.99; drift=tilt_aggression_spike:1) |
| `random` | `gto` | 9.9% | 15680/3641/1565/3114 | 0.657% | preflop_lookup=22665, dcfr_flop_solver=10228, dcfr_turn_solver=4646, dcfr_river_solver=2352 | — |
| `random` | `rnr` | 10.1% | 15672/3624/1556/3148 | 0.649% | preflop_lookup=22667, dcfr_flop_solver=10202, dcfr_turn_solver=4656, dcfr_river_solver=2379 | GTO_Reg:4, LAG:12 (conf=0.86; drift=gear_shift:4, tilt_aggression_spike:4) |
| `tag` | `gto` | 17.2% | 14586/2023/1837/5554 | 0.680% | preflop_lookup=20835, dcfr_flop_solver=12221, dcfr_turn_solver=9074, dcfr_river_solver=6200 | — |
| `tag` | `rnr` | 16.9% | 14636/2012/1840/5512 | 0.473% | preflop_lookup=20804, dcfr_flop_solver=12113, dcfr_turn_solver=8969, dcfr_river_solver=6190 | LAG:3, Loose_Passive:13 (conf=0.98; drift=gear_shift:3, tilt_aggression_spike:4) |
| `lag` | `gto` | 19.4% | 10347/3638/3175/6840 | 0.622% | preflop_lookup=24867, dcfr_flop_solver=18678, dcfr_turn_solver=12912, dcfr_river_solver=7752 | — |
| `lag` | `rnr` | 18.9% | 10646/3562/3171/6621 | 0.443% | preflop_lookup=24765, dcfr_flop_solver=18507, dcfr_turn_solver=12562, dcfr_river_solver=7462 | Maniac:16 (conf=1.00; drift=gear_shift:1, tilt_aggression_spike:5) |
| `tilt` | `gto` | 19.8% | 9477/3997/3446/7080 | 0.579% | preflop_lookup=26445, dcfr_flop_solver=20441, dcfr_turn_solver=13971, dcfr_river_solver=8011 | — |
| `tilt` | `rnr` | 18.8% | 9669/4204/3448/6679 | 0.410% | preflop_lookup=26386, dcfr_flop_solver=20790, dcfr_turn_solver=13443, dcfr_river_solver=7377 | Maniac:16 (conf=1.00; drift=gear_shift:1, tilt_aggression_spike:4) |

### Observed Villain HUD Profiles (Mean Across RNR Seeds)

| Opponent | VPIP | PFR | 3-Bet | Fold to 3-Bet | Flop C-Bet | Fold to Flop C-Bet | WTSD | Postflop Agg |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `self_play` | 54.6% | 40.4% | 9.9% | 73.2% | 27.3% | 34.2% | 49.3% | 20.3% |
| `calling_station` | 97.6% | 8.7% | 8.0% | 0.0% | 28.3% | 0.1% | 62.7% | 22.3% |
| `nit` | 20.5% | 9.1% | 9.2% | 5.2% | 46.9% | 11.7% | 40.2% | 37.0% |
| `random` | 67.3% | 34.0% | 33.5% | 47.0% | 49.8% | 41.5% | 28.9% | 39.4% |
| `tag` | 61.7% | 16.7% | 16.2% | 9.4% | 49.1% | 3.0% | 43.2% | 37.9% |
| `lag` | 88.8% | 25.5% | 24.6% | 1.1% | 60.4% | 5.6% | 34.0% | 48.9% |
| `tilt` | 97.2% | 32.0% | 30.6% | 0.0% | 69.2% | 1.8% | 31.4% | 57.0% |

### AIVAT bb/100 by Final Street & Extended Latency

| Opponent | Arm | Preflop | Flop | Turn | River | Mean Lat (ms) | p99 Lat (ms) |
|---|---|---:|---:|---:|---:|---:|---:|
| `self_play` | `gto` | -0.1 | -1.5 | +9.2 | +8.8 | 36.03 | 227.29 |
| `self_play` | `rnr` | -0.2 | -4.6 | +9.8 | +31.9 | 18.25 | 119.55 |
| `calling_station` | `gto` | -51.5 | -82.5 | -350.0 | +145.4 | 30.02 | 128.43 |
| `calling_station` | `rnr` | -49.9 | -77.4 | -340.2 | +344.6 | 31.05 | 127.71 |
| `nit` | `gto` | +23.5 | -97.4 | -297.3 | +215.3 | 12.11 | 99.25 |
| `nit` | `rnr` | +23.6 | -91.9 | -271.6 | +228.3 | 13.11 | 105.37 |
| `random` | `gto` | +63.5 | +1240.6 | +712.1 | +1762.1 | 13.69 | 98.57 |
| `random` | `rnr` | +62.9 | +1293.8 | +660.8 | +1790.5 | 13.87 | 95.04 |
| `tag` | `gto` | -13.0 | -105.9 | -388.3 | +385.0 | 21.89 | 79.55 |
| `tag` | `rnr` | -13.5 | -93.8 | -360.9 | +467.4 | 23.79 | 127.03 |
| `lag` | `gto` | -61.4 | -110.6 | -409.3 | +698.3 | 21.27 | 111.96 |
| `lag` | `rnr` | -59.5 | -104.7 | -393.0 | +753.3 | 21.79 | 111.15 |
| `tilt` | `gto` | -86.3 | -159.1 | -512.8 | +959.5 | 20.38 | 105.56 |
| `tilt` | `rnr` | -84.1 | -158.8 | -492.1 | +1109.3 | 22.69 | 123.64 |

## 6. Findings & Anomalies Contradicting Poker Expectations

- **[MEDIUM]** `rnr_false_positive_self_play` (`self_play` / `rnr`): Adaptive RNR activated on 31.1% of decisions (10929 / 35096) against a stationary GTO self-play opponent (expected near 0%; likely HU vs 6-max GTO_Reg prior mismatch in poketext-storage).
- **[MEDIUM]** `archetype_misclassification` (`nit` / `rnr`): Nit_Baseline was never classified as `Nit` across 16 seeds (classified as {"GTO_Reg": 16}, mean conf 0.99; HUD VPIP=20.5%, fold_to_3bet=5.2%, fold_to_flop_cbet=11.7%).
- **[MEDIUM]** `drift_alert_false_positive_stationary` (`random` / `rnr`): OpponentModeler fired drift_alert in 8/16 seeds ({"gear_shift": 4, "tilt_aggression_spike": 4}) against stationary opponent `random` (likely caused by cumulative non-resetting `big_pots_lost >= 1` lowering EWMA drift thresholds in poketext-storage/src/opponent.rs).
- **[LOW]** `positional_inversion_btn_vs_bb` (`tag` / `gto`): GTO arm vs `tag` wins significantly less on BTN (+23.2 bb/100) than in BB (+45.9 bb/100), suggesting overly tight HU BTN opening/stealing or under-exploiting villain's BB folds.
- **[MEDIUM]** `drift_alert_false_positive_stationary` (`tag` / `rnr`): OpponentModeler fired drift_alert in 7/16 seeds ({"gear_shift": 3, "tilt_aggression_spike": 4}) against stationary opponent `tag` (likely caused by cumulative non-resetting `big_pots_lost >= 1` lowering EWMA drift thresholds in poketext-storage/src/opponent.rs).
- **[LOW]** `archetype_misclassification` (`tag` / `rnr`): TAG_Baseline was never classified as `TAG` across 16 seeds (classified as {"LAG": 3, "Loose_Passive": 13}, mean conf 0.98; HUD VPIP=61.7%, PFR=16.7%, fold_to_flop_cbet=3.0% — baseline plays much looser/more passively than 6-max TAG).
- **[MEDIUM]** `drift_alert_false_positive_stationary` (`lag` / `rnr`): OpponentModeler fired drift_alert in 6/16 seeds ({"gear_shift": 1, "tilt_aggression_spike": 5}) against stationary opponent `lag` (likely caused by cumulative non-resetting `big_pots_lost >= 1` lowering EWMA drift thresholds in poketext-storage/src/opponent.rs).

## 7. Deep Analysis & Concrete Findings for Other Crates

### What Passed Core Poker Expectations
1. **Self-play symmetry (`self_play / gto`, 24,000 hands / 12,000 duplicate pairs)**:
   - Raw & duplicate-paired: `+6.67 bb/100` (raw 95% CI `[-5.61, +18.96]`, duplicate 95% CI `[-0.20, +13.55]`).
   - AIVAT & AIVAT+Dup: `+1.49 bb/100` (AIVAT 95% CI `[-7.12, +10.11]`, AIVAT+Dup 95% CI `[-4.19, +7.17]`).
   - Zero lies cleanly inside all four 95% CIs; combined AIVAT+Dup reduces variance by **4.68x** (`3.19x` duplicate × `2.03x` AIVAT). Positional split is `+19.2` BTN / `-5.8` BB (healthy HU IP advantage).
   - Adaptive RNR in self-play (`self_play / rnr`, 24,000 hands) also stays statistically indistinguishable from zero (`+4.70 bb/100`, AIVAT+Dup 95% CI `[-0.82, +10.22]`; paired RNR − GTO delta `+3.20`, CI `[-2.56, +8.97]`), showing the KL-budgeted RNR gate prevents self-exploitation even when it falsely activates.
2. **Engine decisively beats every baseline on both GTO and RNR arms** (all 12 baseline arms have strictly positive 95% CIs across Raw, Duplicate, AIVAT, and AIVAT+Dup):
   - `random`: GTO `+504.78` (`[+477.24, +532.32]`), RNR `+514.11` (`[+486.19, +542.03]`).
   - `tilt`: GTO `+148.84` (`[+123.50, +174.17]`), RNR `+176.28` (`[+151.05, +201.50]`).
   - `calling_station`: GTO `+30.71` (`[+12.39, +49.03]`), RNR `+135.62` (`[+116.14, +155.10]`).
   - `lag`: GTO `+101.61` (`[+80.11, +123.12]`), RNR `+113.95` (`[+92.50, +135.39]`).
   - `tag`: GTO `+42.57` (`[+26.40, +58.75]`), RNR `+63.57` (`[+47.31, +79.83]`).
   - `nit`: GTO `+24.30` (`[+16.14, +32.47]`), RNR `+26.28` (`[+18.08, +34.48]`).
3. **Adaptive RNR strictly improves or matches GTO everywhere (never significantly worse)**:
   - Massive statistically significant gains vs `calling_station` (`+104.91 bb/100` AIVAT+Dup, 95% CI `[+88.32, +121.49]`), `tilt` (`+27.44`, `[+3.35, +51.53]`), and `tag` (`+21.00`, `[+7.17, +34.83]`).
   - Non-negative point estimates vs `lag` (`+12.33`), `random` (`+9.33`), and `nit` (`+1.98`).
4. **Variance reduction & solver latency**:
   - Duplicate pairing reduces variance `1.07x–3.23x`, AIVAT `1.72x–2.09x`, and combined AIVAT+Dup **`1.85x–4.86x`** across all 14 arms (never `< 1.0x`).
   - Under 16-thread parallel load, decision latency is well within the `250 ms` solver budget on every arm (`p50`: `0.01–23.90 ms`, `p95`: `53.87–151.16 ms`).

### Issues & Unexpected Results Flagged for Other Crates (No External Edits Made)
1. **Pure GTO underperforms expectations vs `CallingStation` (`+30.71` AIVAT+Dup / `+38.57` dup, lower than vs `TAG` at `+42.57`)** — *Track B (`poketext-engine`)*:
   - Against a `97.6%` VPIP / `0.1%` fold-to-flop-cbet passive station, GTO wins only `+13.6 bb/100` from the BB and `+145.4 bb/100` on river showdowns (vs `+344.6 bb/100` for RNR, a `+104.91 bb/100` paired jump).
   - Because `HybridDecisionRouter::postflop` (`crates/poketext-engine/src/router.rs`) estimates postflop ranges from `preflop_engine.estimate_postflop_hu_ranges` (assuming GTO preflop ranges rather than the villain's actual limping/calling width) and GTO keeps firing balanced bluffs into a `0.1%` folding villain, pure GTO leaves ~100 bb/100 on the table.
2. **RNR false-positive activations in GTO self-play (`31.1%` = `10,929 / 35,096` decisions)** — *`poketext-storage` (`crates/poketext-storage/src/opponent.rs`)*:
   - `ARCHETYPES["GTO_Reg"]` is calibrated for 6-max cash games (`preflop_rfi` raise=`28%`, `flop_cbet`=`55%`, `fold_to_3bet`=`52%`), whereas the router's own HU GTO profile has `VPIP=54.6%`, `PFR=40.4%`, `flop_cbet=27.3%`, `fold_to_3bet=73.2%`. This HU vs 6-max prior mismatch causes `OpponentModeler` to see certified KL/TV deviation against its own GTO router (even classifying GTO self-play as `Nit` in 3/16 seeds).
3. **High false-positive `drift_alert` rate on completely stationary opponents (`37–50%` of seeds)** — *`poketext-storage` (`crates/poketext-storage/src/opponent.rs::detect_drift`)*:
   - Drift alerts fired in `8/16` seeds vs stationary `random`, `7/16` vs stationary `tag`, `6/16` vs stationary `lag`, `3/16` vs stationary `calling_station`, and `1/16` vs stationary `self_play` and `nit` — actually *exceeding* the `5/16` rate on truly non-stationary `tilt`!
   - Root cause: `tilt_context = session.big_pots_lost >= 1 || session.recent_net_bb_ewma <= -25.0`. Because `big_pots_lost` is a cumulative session counter that never decays or resets, over 1,500-hand seeds virtually every opponent permanently satisfies `big_pots_lost >= 1`, lowering the EWMA drift gate (`max_drift >= 0.20`, `agg_delta >= 0.05`) into normal EWMA sampling noise (`EWMA_DECAY = 0.96`).
4. **Archetype misclassification & baseline calibration mismatch (`Nit` -> `GTO_Reg` 16/16; `TAG` -> `Loose_Passive` 13/16, `LAG` 3/16)** — *`poketext-storage` & Track A (`crates/poketext-tables/src/baselines.rs`)*:
   - `Nit_Baseline` enters only `20.5%` of HU hands, so postflop it holds a very narrow strong range and folds only `5.2%` to 3-bets and `11.7%` to flop c-bets. Because `ARCHETYPES["Nit"]` expects `75%` fold-to-3bet and `64%` fold-to-flop-cbet, `OpponentModeler` classifies `Nit_Baseline` as `GTO_Reg` in **16/16 seeds** (`conf=0.99`), limiting RNR's lift vs `nit` to a non-significant `+1.98 bb/100`.
   - `TAG_Baseline` (`vpip_threshold=0.48`, `call_looseness=+0.02` in `HeuristicBaseline`) actually plays `61.7%` VPIP / `16.7%` PFR with `3.0%` fold-to-flop-cbet in HU — behaving like a loose-passive caller rather than a TAG (`TAG: 0/16`, `Loose_Passive: 13/16`).
5. **BTN vs BB positional inversion vs `nit` and `tag` + tight HU preflop profile** — *Track B (`crates/poketext-engine/src/preflop.rs`)*:
   - Against `tag / gto`, Hero wins `+23.2 bb/100` on BTN vs `+45.9 bb/100` in BB; against `nit / gto`, `+18.1` on BTN vs `+31.5` in BB. In `self_play / gto`, `76.7%` (`18,415 / 24,000`) of HU hands end preflop (`VPIP=54.6%`, `PFR=40.4%`), noticeably tighter than equilibrium HU NLHE (~80% BTN open), leaving EV on the table from the BTN against tight/folding BBs.
6. **Misleading metric name `avg_river_exploitability_pct_pot`** — *Track B (`crates/poketext-engine/src/router.rs:646-648`)*:
   - `HybridDecisionRouter::decide` pushes `d.exploitability_pct_pot` for **flop, turn, and river** DCFR solves into `metrics.river_exploitabilities` (reported as `avg_river_exploitability_pct_pot`, here `0.386%–0.762%` of pot). Because flop/turn solves run fewer iterations (`60`/`80`) with a looser `0.35%` target than river (`100` iters / `0.25%`), this conflates all three postflop streets under a river-only metric name.

---
*Full machine-readable results including per-seed breakdowns and HUD profiles are saved in `benchmark_results.json` (generated at unix timestamp 1797783888).*
