# Track E — Engine RNR Bugfix, Opponent-Conditioned Postflop Ranges & DCFR+ Hot-Path Optimization (`poketext-engine`)

## 1. Executive Summary

Track E delivered all three high-impact improvements in `crates/poketext-engine` with zero public API signature changes, zero clippy warnings, exact mathematical parity, and massive release performance gains:

1. **Fixed Critical Swapped RNR Bias Bug (`router.rs::query_rnr`)**: Postflop `query_rnr` previously flipped `(facing_key, unopened_key)` whenever `state.to_call() > 1e-9`, passing `check/bet` posteriors into `rnr.facing` (which `subgame_cfr.rs::model_strategy` applies to `fold/call/raise` villain nodes) and `fold/call/raise` into `rnr.unopened` (which applies to `check/bet` nodes), disabling RNR (`rnr_nodes_modeled == 0`) on every flop/turn/river spot where Hero faced a bet. Fixed so `rnr.facing` always queries `flop_vs_cbet` / `turn_vs_bet` / `river_vs_bet`, `rnr.unopened` always queries `flop_cbet` / `turn_barrel` / `river_bet`, and preflop queries `preflop_vs_open` (RFI) / `preflop_vs_3bet` (facing raise). Postflop decision metadata now also surfaces `rnr_nodes_modeled` and `range_conditioned`.
2. **Implemented Confidence-Shrunk Opponent-Conditioned Postflop Ranges (`preflop.rs` + `router.rs`)**: Added `OpponentRangeProfile` and `PreflopEngine::estimate_postflop_hu_ranges_conditioned` (keeping `estimate_postflop_hu_ranges` signature unchanged). When `enable_rnr && rnr.p > 1e-6 && hands_played >= 30`, **only Villain's** starting preflop range is smoothly conditioned on observed HUD `vpip`/`pfr`/`three_bet` with conservative Bayesian shrinkage `alpha = ((rnr.p / 0.65).clamp(0, 1) * (hands / (hands + 60))).clamp(0, 0.85)` before postflop `narrow_range`:
   - Tighter-than-GTO opponents (e.g., 20% VPIP Nit): top-percentile combos remain at full weight while marginal/weak combos smoothly decay toward a conservative `0.05` floor (never zeroed out).
   - Wider-than-GTO / limping-calling opponents (e.g., 97% VPIP Calling Station): weaker playable/offsuit combos from the folded tail are proportionally added/upweighted while preserving calling-range upper caps (never uncapping a flatting range with `AA`/`KK`).
   - Balanced GTO opponents (within deadband around format baseline, e.g., HU `77% VPIP / 52% PFR / 15% 3-bet`), `rnr.p == 0`, or `hands_played < 30`: **exact zero distortion** (100% identical to GTO).
3. **Major Hot-Path Performance Optimization (`subgame_cfr.rs`, `native.rs`, `preflop.rs`)**: Eliminated per-iteration/per-node heap allocations via per-depth `Scratch` buffers, switched `Node` regrets/strategy sums to unit-stride action-major layout, replaced dense `compat * opp` with exact `O(n0 + n1)` 52-card inclusion-exclusion (`CompatKernel::CardBlocker` / `AllOnes`), added an exact `O(n0 + n1)` sorted rank-group `WinKernel::RiverSweep` for river solves, added 4-row blocked row-major SIMD `saxpy_mat_into` with zero-reach skipping for dense turn/flop equity matrices, optimized `native.rs` with branchless `i32` runout comparisons and 4-slot blocker correction, and cached default preflop notation ranges.
   - **1T CPU speedups**: `river solve 120×120 200it` **17.7× faster** (`150.0 ms → 8.48 ms`), `turn solve 100×100 120it` **10.5× faster** (`73.7 ms → 7.04 ms`), `flop solve 100×100 80it` **7.7× faster** (`64.5 ms → 8.33 ms`), `router decide river` **36.2× faster** (`812.5 ms → 22.42 ms`).
   - **MT Wall speedups**: `river solve` **22.7×**, `turn solve` **13.8×**, `flop solve` **12.2×**, `router decide river` **45.3×** (`985.9 ms → 21.78 ms`).
   - **Full `fundamentals-sweep` (seed `20261220`)**: **0 hard-invariant violations** across 7,000 postflop spots, 6,000 router decisions, and 1,108,640 preflop decisions; wall time dropped from **75.3 s → 17.6 s** (**4.3× faster**).

---

## 2. Release Benchmark Results (`engine-bench`, Before vs. After)

All measurements were taken on the same host in `--release` mode (`CARGO_TARGET_DIR=target-qb`) using `target-qb\release\engine-bench.exe`:
- **1T CPU**: `RAYON_NUM_THREADS=1`, median across 5 warmed runs (`reports/track_e_bench_before.txt` vs `reports/track_e_bench_after.txt`).
- **MT Wall**: default rayon thread pool, median across 3 warmed runs.

| Benchmark (`engine-bench`) | Before 1T CPU (med) | After 1T CPU (med) | 1T Speedup | Before MT Wall (med) | After MT Wall (med) | MT Speedup |
|---|---:|---:|---:|---:|---:|---:|
| **7-card evaluation** | 47.70M h/cpu-s | **58.90M h/cpu-s** | **1.23×** | 85.82M h/s | **122.15M h/s** | **1.42×** |
| **river 100×100 matrix** | 0.163 ms | **0.020 ms** | **8.15×** | 0.190 ms | **0.021 ms** | **9.05×** |
| **turn 100×100 matrix** | 1.377 ms | **0.462 ms** | **2.98×** | 0.716 ms | **0.355 ms** | **2.02×** |
| **flop 100×100 sampled/180** | 9.804 ms | **2.762 ms** | **3.55×** | 2.166 ms | **0.701 ms** | **3.09×** |
| **flop 100×100 exact** | 31.250 ms | **12.195 ms** | **2.56×** | 7.219 ms | **2.060 ms** | **3.50×** |
| **river solve 120×120 200it** | 150.000 ms | **8.475 ms** | **17.70×** | 190.422 ms | **8.379 ms** | **22.73×** |
| **turn solve 100×100 120it** | 73.661 ms | **7.042 ms** | **10.46×** | 93.793 ms | **6.787 ms** | **13.82×** |
| **flop solve 100×100 80it (no cache)** | 64.453 ms | **8.333 ms** | **7.73×** | 72.002 ms | **5.914 ms** | **12.17×** |
| **preflop evaluate 338 decisions** | 0.682 ms | **0.633 ms** | **1.08×** | 0.834 ms | **0.622 ms** | **1.34×** |
| **router decide river (default cfg)** | 812.500 ms | **22.418 ms** | **36.24×** | 985.949 ms | **21.782 ms** | **45.26×** |

### Key Optimization Techniques Applied
- **`subgame_cfr.rs`**:
  - **Zero-allocation DCFR+ hot loop**: Pre-allocated per-depth `DepthFrame` buffers and `TermScratch` passed recursively via `split_first_mut()`, eliminating all per-node `Vec` allocations across `traverse`, `eval`, `best_response`, `exploitability`, and `root_evs`.
  - **Action-major `Node` storage** (`[j * hands + i]`) with single-vector `model: Option<Vec<f64>>` (length `actions.len()` instead of `hands * actions.len()`), turning regret matching, RNR blending, reach scaling, and regret/strategy-sum updates into contiguous unit-stride SIMD loops with 1 division per hand.
  - **Exact `O(n0 + n1)` `CompatKernel`**: Automatic detection of `AllOnes` and Hold'em `CardBlocker` (52-card inclusion-exclusion with exact identical-combo correction), eliminating dense `compat * opp` matrix multiplications on all flop, turn, and river fold/showdown terminals.
  - **Exact `O(n0 + n1)` `WinKernel::RiverSweep`**: Sorted rank-group forward/backward sweep with 52-card blocker arrays in `RiverDCFRSolver::solve`, bypassing both matrix construction and `O(n0 × n1)` showdown multiplications. Verified identical to `< 1e-10` against the dense matrix kernel (`subgame_cfr::tests::river_sweep_matches_dense_matrix_kernel_exactly`).
  - **4-row blocked `saxpy_mat_into`**: Accumulates 4 non-zero rows per pass over `out` on transposed/row-major matrices (`win_t` / `win`), skipping exact-zero reach entries and cutting L1 load/store traffic by 4× on turn and flop solves.
  - **Terminal & range-prep fast paths**: Fold `mult == 0.0` short-circuit, zero-reach terminal skip, `eval`/`best_response` zero-reach subtree skip, and `sort_by_cached_key` with stack `[Card; 7]` in `prepare_range_items`.
- **`native.rs`**:
  - Added `Matrix::row` and `Matrix::transpose`.
  - Single-pass flat allocation in `river_matrices`; flat `par_chunks_mut` + branchless `i32` score comparisons (`0` sentinel for blocked runouts) in `turn_expected_matrices` and `flop_expected_matrices`, plus exact 4-slot blocker correction in `turn_expected_matrices` (verified against brute-force reference to `< 1e-12`).
- **`preflop.rs`**:
  - Lock-free `once_cell::sync::Lazy` cache for default range-table notation strings (`range_from_notation_cached`) and stack `[u8; 7]` evaluation in `narrow_range`.

---

## 3. RNR Bugfix & Opponent-Conditioned Range Summary

### Objective 1 — Swapped RNR Bias Fix (`crates/poketext-engine/src/router.rs`)
- **Root cause**: In `HybridDecisionRouter::query_rnr`, whenever `state.to_call() > 1e-9` on Flop/Turn/River, `facing_key` was set to `flop_cbet` / `turn_barrel` / `river_bet` (`{check, bet}`) and `unopened_key` was set to `flop_vs_cbet` / `turn_vs_bet` / `river_vs_bet` (`{fold, call, raise}`). Because `subgame_cfr.rs::model_strategy` always looks up `facing` at facing-bet villain nodes and `unopened` at unopened villain nodes, zero action keys matched, `rnr_nodes_modeled` collapsed to `0`, and RNR silently reverted to `rp = 0.0` whenever Hero faced a bet.
- **Fix**: Postflop `query_rnr` now unconditionally maps:
  - `Street::Flop => ("flop_vs_cbet", Some("flop_cbet"))`
  - `Street::Turn => ("turn_vs_bet", Some("turn_barrel"))`
  - `Street::River => ("river_vs_bet", Some("river_bet"))`
  - `Street::Preflop` maps `raises == 0 => "preflop_vs_open"`, `raises >= 1 => "preflop_vs_3bet"`, matching what `PreflopEngine::evaluate` reads (`villain_bias["fold"]`).
- **Verification**: `regression_rnr_facing_bet_models_villain_nodes_and_applies_correct_biases` proves `rnr_nodes_modeled > 0` across Flop, Turn, and River facing-bet spots against both Calling Station and Nit, proves `facing` biases villain facing-bet nodes while `unopened` biases villain unopened nodes on a solved tree, and verifies preflop node keys and 3-bet adaptation. `regression_rnr_p0_with_extreme_profile_equals_gto_bit_for_bit` confirms bit-for-bit equality to GTO whenever `rnr_p == 0`.

### Objective 2 — Confidence-Shrunk Opponent-Conditioned Postflop Ranges (`preflop.rs` + `router.rs`)
- **Activation**: Only when `enable_rnr && rnr.p > 1e-6 && hands_played >= 30` and observed HUD stats fall outside the normal format GTO band (`|vpip - gto_vpip| <= 0.08 && |pfr - gto_pfr| <= 0.08 && |three_bet - gto_3bet| <= 0.06`, with HU baseline `(0.77, 0.52, 0.15)`, 6-max `(0.35, 0.22, 0.12)`, full-ring `(0.28, 0.17, 0.09)`).
- **Shrinkage**: `alpha = ((rnr_p / 0.65).clamp(0.0, 1.0) * (hands / (hands + 60.0))).clamp(0.0, 0.85)`.
- **Behavior**:
  - Conditions **only Villain's** starting preflop range prior to postflop `narrow_range` (Hero's range and Hero's combo are never altered).
  - Tight villains (e.g., 20% VPIP Nit): top-percentile combos remain at `1.0×` original weight; marginal combos decay smoothly via `floor + (1 - floor) / (1 + x^2)` (`floor = 0.05`, never zeroing valid combos).
  - Loose/passive villains (e.g., 97% VPIP Calling Station): proportionally expands the folded tail (`score <= upper_cap` on capped calling ranges so `AA`/`KK` are never erroneously injected into flatting ranges), strictly increasing combo mass/count and decreasing average preflop strength.
- **Verification**: Locked down by `preflop::tests::opponent_range_conditioning_tightens_nit_widens_station_and_preserves_gto` and `tests/fundamentals.rs::regression_opponent_conditioned_postflop_ranges_and_router_integration`.

---

## 4. Verification Results

| Check | Exact Command | Result |
|---|---|---|
| Release test suite | `cargo test -p poketext-engine --release` | **44 / 44 passed** (17 unit + 27 fundamentals, 0 failed) |
| Strict lint check | `cargo clippy -p poketext-engine --all-targets -- -D warnings` | **0 warnings** |
| Downstream API compatibility | `cargo check -p poketext-bench` | **0 errors** (compiles `poketext-storage`, `poketext-tables`, `poketext-engine`, `poketext-bench`) |
| Full fundamentals sweep (seed `20261220`) | `target-qb\release\fundamentals-sweep.exe --seed 20261220 --river 4000 --turn 2000 --flop 1000 --router 2000 --preflop --max-combos 80 --extra-every 4 --out reports/track_e_sweep_seed20261220.json` | **0 hard-invariant violations** across 7,000 postflop spots, 6,000 router decisions, and 1,108,640 preflop decisions; **17.59 s** total wall time (4.28× faster than Track B's 75.3 s) |

### Sweep Highlight Summary (`reports/track_e_sweep_seed20261220.json`)
- **Solver invariants**: `solve_ok` 0/7,000; `strategy_is_distribution` 0/7,000; `no_nan_or_inf` 0/7,000; `ev_sum_equals_pot_minus_rake` 0/7,000; `exploitability_non_negative` 0/7,000; `root_actions_legal` 0/7,000; `nuts_never_fold` 0/11,489; `dead_hand_never_calls` 0/10,767; `rake_never_more_calls_call_or_fold` 0/2,284; `rnr_p0_equals_gto` 0/1,750; `rnr_outputs_valid` 0/1,750; `exploitability_below_target` 0/7,000; `exploitability_trend_down_with_iterations` 0/1,750; `exploitability_at_400_below_target` 0/1,750. (Only 21 expected `info_exploitability_step_monotone` diagnostic bumps, consistent with Track B.)
- **Router invariants**: 0 violations across all 6,000 decisions (2,000/street). Latencies:
  - River: mean `3.53 ms`, p50 `1.94 ms`, p95 `13.95 ms` (exploitability mean `0.073%` pot)
  - Turn: mean `5.03 ms`, p50 `3.02 ms`, p95 `14.95 ms` (exploitability mean `0.113%` pot)
  - Flop: mean `5.82 ms`, p50 `3.77 ms`, p95 `12.52 ms` (exploitability mean `0.124%` pot)
- **Preflop grid**: 0 violations across all 1,108,640 evaluated grid decisions.

## 5. Recorded Artifacts
- `desktop/reports/track_e_engine_perf_rnr.md` (this report)
- `desktop/reports/track_e_bench_before.txt` (pre-edit `engine-bench` 5× 1T + 3× MT)
- `desktop/reports/track_e_bench_after.txt` (post-edit `engine-bench` 5× 1T + 3× MT)
- `desktop/reports/track_e_sweep_seed20261220.json` and `desktop/reports/track_e_sweep_seed20261220.txt`
