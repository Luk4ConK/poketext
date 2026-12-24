# Track J — 2-Street Turn→River DCFR+ Performance Turbo & Cap-Aware Preflop Rake (`crates/poketext-engine`)

## 1. Executive Summary

Track J eliminates the 2-street Turn→River DCFR+ latency bottleneck introduced in Track I (`bd94067`) **without reverting to 1-street turn**, **without reducing `turn_river_runouts` below 12**, and with **0 hard-invariant violations**, while making `PreflopEngine` cap-aware using the same smooth effective-rake law as Track H (`poketext-storage::effective_rake`):

| Metric (`--release`, `CARGO_TARGET_DIR=target-qb`) | Before (`bd94067`) | After (Track J) | Speedup / Delta |
|---|---:|---:|---:|
| **`turn 2-street (12r, 50×50, 80it)`** (1T CPU, same host) | 75.893 ms | **19.231 ms** | **3.95×** (**8.45×** vs Track I `162.5 ms`) |
| **`turn 2-street (12r, 50×50, 80it)`** (MT wall, same host) | 77.114 ms | **21.984 ms** | **3.51×** (**7.11×** vs Track I `156.4 ms`) |
| **`turn 2-street (exact 44r, 40×40, 100it)`** (1T CPU, same host) | 334.375 ms | **68.359 ms** | **4.89×** (**9.51×** vs Track I `650.0 ms`) |
| **`river solve 120×120 200it`** (1T CPU, same host) | 10.204 ms | **7.463 ms** | **1.37×** |
| **`poketext-bench` 4-seed `self_play / gto`** (2,000 hands) | 90.2 s (`22.2 h/s`) | **14.4 s (`138.9 h/s`)** | **6.26×** |
| **`poketext-bench` 4-seed latency p50 / p95 / p99 / mean** | 3.36 / 218.95 / 371.85 / 36.84 ms | **1.87 / 31.90 / 38.84 / 5.50 ms** | **6.86× p95 / 9.57× p99** |
| **`fundamentals-sweep` `turn` (1,000 spots, seed `20261220`)** | 22.3 s (Track I) | **5.9 s** | **3.78×** |
| **`fundamentals-sweep` hard-invariant violations** | 2 (`exploitability_below_target.turn`) | **0 / 1,117,640+ checks** | **100% pass** |
| **`cargo test -p poketext-engine --release`** | 51 passed | **56 passed, 0 failed** | +5 new tests |
| **`cargo clippy -p poketext-engine --all-targets -- -D warnings`** | 0 warnings | **0 warnings** | Clean |
| **`cargo check -p poketext-bench`** | 0 errors | **0 errors** | Zero API breakage |

---

## 2. Phase Profile of `TurnTwoStreetSolver` (Before Optimization)

Cold single-threaded release micro-profiling on commit `bd94067` confirmed that DCFR+ `traverse` dominated runtime (87%–96%), with per-river recursive `Node` heap allocations (`~3,780` per-node `Vec` allocations across 7 `RiverChance` nodes × 12 rivers = 384 river decision nodes + 216 fold leaves + 300 showdown leaves) as the second-largest cost:

| Case (`bd94067` baseline, `--release`) | Total | Range Prep | Tree Build / Allocs | `TwoStreetPayoffs::build` | DCFR+ `traverse` | `exploitability()` | `root_evs()` / Post |
|---|---:|---:|---:|---:|---:|---:|---:|
| `12r, 50×50, 80it` (unopened) | 345.76 ms | 0.42 ms (0.1%) | 35.97 ms (10.4%) | 0.87 ms (0.3%) | **301.10 ms (87.1%)** | 6.52 ms (1.9%) | 0.89 ms (0.3%) |
| `44r, 40×40, 100it` (unopened) | 1196.38 ms | 0.11 ms (0.0%) | 5.55 ms (0.5%) | 0.86 ms (0.1%) | **1152.13 ms (96.3%)** | 34.82 ms (2.9%) | 2.91 ms (0.2%) |

---

## 3. Optimizations Implemented

### 3.1 Flat Contiguous River Arena & `f32` Slabs ([turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs))
- Replaced per-river cloned recursive `Node` trees inside `TurnNode::RiverChance` with ONE shared **`RiverTemplate`** (`FlatRiverNode` topology with precomputed fold/showdown `(k0, k1)` constants and `is_fold_call_leaf` flag) and two flat contiguous `Vec<f32>` slabs (`regret`, `strategy_sum`) across all `K` river runouts.
- Eliminated ~3,780 per-node `Vec` heap allocations per turn solve, reducing tree build time from `5–35 ms` to `~0.24 ms`.
- Exact `f64` evaluation (`eval_river`, `best_response_river`) reads the `f32` `strategy_sum` slab into `f64` and evaluates against `f64` `PayoffEngine`, preserving exact chip conservation (`< 1e-12`) and non-negative Nash exploitability.

### 3.2 SIMD-Aligned `DenseF32RiverPayoffs` & Runtime-Dispatched AVX2+FMA Kernels ([turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs))
- For `n0 <= 64 && n1 <= 64` (covering all default 50×50 and 40×40 2-street turn solves), `DenseF32RiverPayoffs` precomputes SIMD-aligned (`stride = (n + 7) & !7`) `f32` `compat_01/10` (L1-resident, 11.2 KB) and per-river `win_01/10` (L2-resident, 134 KB per direction for 12 rivers) tables.
- **`dense_showdown_f32_avx2<WRITE_FOLD>`**: Single-pass register-blocked AVX2+FMA SAXPY over branchlessly collected non-zero opponent reaches (`collect_nz_branchless`), loading final scalar broadcasts (`v_half`, `v_hpc`, `v_fm`) *after* the `nz` loop so `stride = 56` fits in 15 YMM registers with zero stack spills.
- **`dense_dual_f32_avx2`**: Fused single-pass kernel for opponent `(Fold, Showdown)` leaves (`out = compat * (fold_mult * cr0 + half * cr1) + win * (half_plus_c * cr1)`), collapsing fold + showdown + vector addition into ONE pass using only `stride / 8` accumulators.
- **Fused `traverse_river_dense_f32`**: Specialized branchless 2-action `(Fold, Showdown)` leaf update for `player == upd` and `player != upd`, fused `(Fold, Showdown)` prefix for `a >= 3` facing-bet nodes, and specialized `a == 2` / `a == 3` regret matching in `flat_current_into_f32`, compiled inside `#[target_feature(enable = "avx2,fma")] traverse_river_chance_dense_avx2` with a portable scalar fallback and `RiverSweep` fallback for `n > 64`.
- **Empirical note**: We also benchmarked replacing the L1-resident `compat` AVX2 multiply with an O(n) scalar `f32` `CardBlocker` loop (`26.67 ms` vs `21.98 ms`, +21% slower due to store-to-load forwarding stalls on consecutive combos sharing `c0` such as `AsKs/AsQs/AsJs`) and kept the faster AVX2 `compat + win` + `dense_dual_f32_avx2` design.

### 3.3 Exact Terminal Zero-Reach Pruning & Discounting Soundness ([turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs))
- Tested decision-node zero-opponent-reach pruning (`t > 4`) against `fundamentals-sweep`: skipping decision nodes when opponent reach hits zero leaves `regret` and `strategy_sum` undiscounted by `pos`/`sd` and drops `reach * c` strategy accumulation, causing 1 `rake_never_more_calls_call_or_fold.turn` violation (`[turn:656]`) and 1 `exploitability_below_target.turn` tail (`[turn:668]`, `0.5636%`).
- Kept **100% exact zero-reach terminal pruning** (`nz_len == 0` short-circuit in all terminal kernels + `if !any_nz && cnode.kind != 0 { continue; }`) while leaving decision nodes unpruned so DCFR+ discounting and best-response strategy sums remain exact. Cost: only `~1.5 ms`, with **0 hard-invariant violations across all 1,000 turn spots (`1,000 / 1,000` below target exploitability, improving even over Track I's `998 / 1,000`)**.
- Also skipped redundant intermediate `exploitability()` calls inside `solve_with_tree` when `target_exploitability_pct <= 0.0` (early stop disabled; exact final exploitability is still always computed at the terminal iteration or time-budget cutoff).

### 3.4 Single-Pass Collapsed `RiverSweep` & Compact `TwoStreetPayoffs::build` ([subgame_cfr.rs](../crates/poketext-engine/src/subgame_cfr.rs), [turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs))
- Collapsed `WinKernel::RiverSweep` in `subgame_cfr.rs` from a 2-pass forward+backward sweep into a single algebraic forward pass (`SweepSegment` + `river_sweep_inner<WRITE_FOLD>`) computing `lose_pay * cm + half_plus_c * (2*wins + ties)` with branchless `same_opp` sentinel indexing and fused `PayoffEngine::fold_and_showdown_into`, speeding up `river solve 120×120 200it` by **1.37×** as well.
- Replaced `TwoStreetPayoffs::exact_turn_payoff: Option<PayoffEngine>` (which constructed two dense `n0 × n1` matrices + transposes) with compact per-combo dominance flags (`purify_flags: Option<Vec<u8>>` + `purify_root_with_flags`), computed inline during `all_in_win` build or with early exit when no turn all-in node exists.

### 3.5 Pure-GTO Canonical Turn LRU Cache ([isomorphism.rs](../crates/poketext-engine/src/isomorphism.rs), [postflop_solver.rs](../crates/poketext-engine/src/postflop_solver.rs))
- Added `CanonicalTurn` and `canonicalize_turn(board: &[Card])` (exact canonicalization over all 24 suit permutations).
- Added a pure-GTO (`rnr <= 1e-9`) canonical Turn LRU cache in `DepthLimitedPostflopSolver::solve_turn`, keyed on `TurnCacheKey` (canonical `[Card; 4]`, 64-bit FNV-1a hashes + lengths of canonical OOP/IP ranges, `1e-6`-quantized `spr/c0/c1/cap/rake`, `acting`, `checks`, `raises`, `two_street`).
- Solves normalized (`pot = 1.0`) on the canonical board and unmaps/scales via `unmap_scale_turn`. Verified in `turn_canonical_cache_exactness_and_rnr_bypass`:
  - Suit-isomorphic + 2× scaled turn board hits the cache and matches a fresh uncached solve to **`< 1e-12`** across every combo's strategy, EVs, `oop_ev`, and `ip_ev`.
  - Any `rnr > 1e-9` strictly bypasses the cache (zero hit/miss pollution).
- Updated [engine-bench.rs](../crates/poketext-engine/src/bin/engine-bench.rs) to set `cache_capacity: 0` on `pf_2s_12` and `pf_2s_44` so `engine-bench` always measures honest uncached single-threaded solver speed.

### 3.6 OOP / IP Symmetry Audit
- Verified `TurnTwoStreetSolver` has zero structural OOP/IP asymmetry:
  - Unit test `two_street_dense_f32_parity_pruning_and_oop_ip_symmetry` verifies exact chip conservation (`|oop_ev + ip_ev - pot| < 1e-8`), `DenseF32` vs `RiverSweep` EV/exploitability parity, IP positional edge on symmetric ranges (`ip_ev >= oop_ev`), and both `acting = 0` and `acting = 1` (after-check and facing-bet) convergence.
  - In `poketext-bench` (`self_play / gto`), 4-seed `aivat+dup = +8.91 [-18.25, +36.07] bb/100` (baseline `+11.05 [-16.89, +39.00]`), and a 16-seed check (`4,000` hands) yielded `dup = -3.04, aivat+dup = -8.76 bb/100` — flipping sign and confirming the earlier `+9.74` observation was finite-sample Monte Carlo variance (with zero systematic seat bias), while eliminating the 250 ms timeout jitter (`p99: 371.85 ms → 38.84 ms`).

### 3.7 Cap-Aware Preflop Rake ([preflop.rs](../crates/poketext-engine/src/preflop.rs), [fundamentals.rs](../crates/poketext-engine/tests/fundamentals.rs))
- Added `pub fn effective_preflop_rake(rake_pct: f64, rake_cap_bb: f64) -> f64` matching Track H's `poketext-storage::effective_rake`:
  $$r_{\text{eff}} = r \cdot \left(1 - e^{-\text{cap\_bb} / (20 r)}\right) \quad (\text{cap\_bb} > 0), \qquad r_{\text{eff}} = r \quad (\text{uncapped}), \qquad r_{\text{eff}} = 0 \quad (r \le 0).$$
- Wired `rake_cap_bb = s.rake_cap / s.big_blind` into `PreflopEngine::evaluate` (`rake = (r_eff * 3.0).clamp(0.0, 0.25)` and HU BTN limp gate `r_eff < 0.03`).
- Verified by unit test `cap_aware_preflop_rake_monotonicity_and_zero_invariance` and 169-hand grid fundamentals test `preflop_cap_aware_rake_tightens_monotonically_across_169_hands`:
  - `0%` rake is **bit-identical** across all `rake_cap` values.
  - `r_eff` is strictly monotone in both `rake_pct` and `rake_cap_bb`.
  - Full 169-hand HU BTN RFI, BB call vs open, and BTN call vs 3-bet all strictly tighten in order: `0% > 5%/1bb > 5%/2bb > 5%/3bb > 5%/uncapped`.

---

## 4. Detailed Release Benchmark Results

### 4.1 `engine-bench` (`--release`, same uncontended host)

| Benchmark (`engine-bench.exe`) | Before MT Wall (`bd94067`) | After MT Wall (Track J) | After 1T CPU (`RAYON_NUM_THREADS=1`) | Track I Ref 1T CPU | 1T Speedup vs Same-Host (`bd94067` CPU) |
|---|---:|---:|---:|---:|---:|
| `7-card evaluation` | 80.43M h/s | 127.82M h/s | 53.00M h/cpu-s | — | — |
| `river 100×100` | 0.031 ms | 0.025 ms | 0.026 ms | 0.069 ms | 1.19× |
| `turn 100×100` | 0.479 ms | 0.387 ms | 0.519 ms | 1.096 ms | — |
| `flop 100×100 sampled/180` | 0.880 ms | 0.740 ms | 2.793 ms | 5.102 ms | — |
| `flop 100×100 exact` | 2.503 ms | 2.340 ms | 11.364 ms | 23.810 ms | — |
| `river solve 120×120 200it` | 10.104 ms | 7.932 ms | **7.463 ms** | 19.231 ms | **1.37×** |
| `turn solve 100×100 120it (1-street)` | 8.228 ms | 8.232 ms | 6.410 ms | 15.152 ms | — |
| **`turn 2-street (12 runouts, 50×50, 80it)`** | 77.114 ms | **21.984 ms** | **19.231 ms** | 162.500 ms | **3.95×** (**8.45×** vs Track I) |
| **`turn 2-street (exact 44 runouts, 40×40, 100it)`** | 335.685 ms | **70.467 ms** | **68.359 ms** | 650.000 ms | **4.89×** (**9.51×** vs Track I) |
| `flop solve 100×100 80it (no cache)` | 6.882 ms | 6.213 ms | 7.812 ms | — | — |
| `flop solve default (200it, 240r, no cache)` | 6.724 ms | 6.334 ms | 9.259 ms | 17.780 ms | — |
| `preflop evaluate 338 decisions` | 0.698 ms | 0.611 ms | 0.612 ms | — | 1.15× |
| `router decide river (default config)` | 24.381 ms | 19.569 ms | **19.231 ms** | 54.688 ms | **1.30×** |

*(Note: `turn_river_runouts = 12` was kept unchanged because `19.2 ms` 1T CPU already beats the `< 35 ms` target with >1.8× headroom.)*

### 4.2 Live HU Match Benchmark (`poketext-bench --opponents self_play --arms gto`)

Exact same 4 seeds (`2026, 3026, 4026, 5026`, `--deals-per-seed 250 --seeds 4`, 2,000 hands, 16 rayon threads):

| Metric (`self_play / gto`) | Before (`bd94067`) | After (Track J) | Improvement |
|---|---:|---:|---:|
| Wall time | 90.2 s | **14.4 s** | **6.26× faster** |
| Throughput (`h/s`, 4 seeds) | 22.2 h/s | **138.9 h/s** | **6.26×** |
| Latency mean | 36.84 ms | **5.50 ms** | **6.70× faster** |
| Latency p50 | 3.36 ms | **1.87 ms** | **1.80× faster** |
| Latency p95 | 218.95 ms | **31.90 ms** | **6.86× faster** (`< 60 ms` target) |
| Latency p99 | 371.85 ms | **38.84 ms** | **9.57× faster** (0 budget timeouts) |
| Avg Postflop Exploitability | 0.270% pot | **0.272% pot** | Parity |
| `aivat+dup` (95% CI) | +11.05 [-16.89, +39.00] | **+8.91 [-18.25, +36.07]** | 0 in CI, 0 anomalies |

Additional 16-seed full-core check (`--deals-per-seed 125 --seeds 16`, 4,000 hands): finished in **15.5 s (`258.5 h/s`)**, `dup = -3.04`, `aivat+dup = -8.76 bb/100`, `lat p50/p95 = 3.59 / 71.59 ms`, 0 anomalies.

---

## 5. Verification Summary

1. **`cargo clippy -p poketext-engine --all-targets -- -D warnings`**: **0 warnings**.
2. **`cargo check -p poketext-bench`**: **0 errors**.
3. **`cargo test -p poketext-engine --release`**: **56 / 56 passed** (28 lib unit tests in 0.59 s + 28 fundamentals tests in 2.45 s), including 5 new tests:
   - `turn_two_street::tests::two_street_dense_f32_parity_pruning_and_oop_ip_symmetry`
   - `isomorphism::tests::turn_iso`
   - `postflop_solver::tests::turn_canonical_cache_exactness_and_rnr_bypass`
   - `preflop::tests::cap_aware_preflop_rake_monotonicity_and_zero_invariance`
   - `fundamentals::preflop_cap_aware_rake_tightens_monotonically_across_169_hands`
4. **`fundamentals-sweep --seed 20261220 --river 4000 --turn 1000 --flop 1000 --router 1000 --preflop --max-combos 50 --extra-every 4`**:
   - Total runtime: **17.9 s** (`river 4000`: 1.7 s, `turn 1000`: 5.9 s, `flop 1000`: 3.5 s, `router 3000`: 2.3 s, `preflop 1,108,640`: 4.5 s).
   - **0 hard-invariant violations** across all 6,000 postflop spots, 3,000 router decisions, and 1,108,640 preflop decisions:
     - `ev_sum_equals_pot_minus_rake`: **6,000 / 6,000** (0 violations)
     - `exploitability_non_negative`: **6,000 / 6,000** (0 violations)
     - `exploitability_below_target` (R/T/F): **4,000 / 4,000**, **1,000 / 1,000**, **1,000 / 1,000** (0 violations)
     - `exploitability_at_400_below_target` (R/T/F): **1,500 / 1,500** (0 violations)
     - `nuts_never_fold`: **7,818 / 7,818** (0 violations)
     - `dead_hand_never_calls`: **7,482 / 7,482** (0 violations)
     - `rake_never_more_calls_call_or_fold` (R/T/F): **1,950 / 1,950** (0 violations)
     - `rnr_p0_equals_gto` & `rnr_outputs_valid`: **1,500 / 1,500** (0 violations)
     - `router_*` (3,000 decisions) & `preflop_*` (1,108,640 decisions): **0 violations**
     - *(Only the 26 advisory `info_exploitability_step_monotone` non-monotone DCFR+ step oscillations: 17 river, 8 turn, 1 flop.)*

---

## 6. Files Modified (Exclusive Ownership)

- [desktop/crates/poketext-engine/src/turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs)
- [desktop/crates/poketext-engine/src/subgame_cfr.rs](../crates/poketext-engine/src/subgame_cfr.rs)
- [desktop/crates/poketext-engine/src/isomorphism.rs](../crates/poketext-engine/src/isomorphism.rs)
- [desktop/crates/poketext-engine/src/postflop_solver.rs](../crates/poketext-engine/src/postflop_solver.rs)
- [desktop/crates/poketext-engine/src/preflop.rs](../crates/poketext-engine/src/preflop.rs)
- [desktop/crates/poketext-engine/src/bin/engine-bench.rs](../crates/poketext-engine/src/bin/engine-bench.rs)
- [desktop/crates/poketext-engine/tests/fundamentals.rs](../crates/poketext-engine/tests/fundamentals.rs)
- [desktop/reports/track_j_engine_turbo.md](./track_j_engine_turbo.md)
