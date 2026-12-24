# Track I — 2-Street Turn→River DCFR+ Subgame Solver & Flop Precision Upgrade

## 1. Summary

Track I replaced the 1-street expected-equity Turn abstraction in `crates/poketext-engine` with a clean, modular **coupled 2-street Turn→River DCFR+ subgame solver** ([turn_two_street.rs](../crates/poketext-engine/src/turn_two_street.rs)), wired into `DepthLimitedPostflopSolver::solve_turn` ([postflop_solver.rs](../crates/poketext-engine/src/postflop_solver.rs)), and upgraded default Flop precision (`flop_iterations: 120 -> 200`, `flop_runouts: 180 -> 240`) with zero public API breakage.

### Key Architectural Details
- **Coupled 2-Street Tree (`turn_two_street.rs`):**
  - Turn betting tree (`check`, `bet`, `call`, `fold`, `raise`, `all_in`) with exact turn-fold rake/cap payoffs and exact 44-river equity evaluation on turn all-in terminals (`native::turn_expected_matrices`).
  - Non-all-in turn continuations (`check-check`, `bet-call`) branch through river **Chance Nodes** over deterministic stratified river runouts (`turn_river_runouts = 12` default covering flush-completing, straight-completing, board-pairing, high, and low bricks; `0` or `>= 44` solves all 44 exact river cards).
  - Each river branch plays a full coupled River street (`acting = 0` OOP first, `pot_river = pot + 2 * c_turn`, `rem_stack = stack - c_turn`, rake capped on total pot, RNR modeling on villain nodes) reusing `CompatKernel` + `WinKernel::RiverSweep` and pre-allocated zero-allocation scratch frames.
  - Exact blocker-aware probability weighting preserves zero-sum chip conservation (`oop_ev + ip_ev == pot - expected_rake`) and non-negative Nash exploitability across both exact 44-river and stratified 12-river solves.
- **Additive Config (`PostflopDepthLimitedConfig`):** `enable_two_street_turn: true`, `turn_river_runouts: 12`, `turn_two_street_max_combos: 50`, `turn_river_bet_sizes_pot: vec![0.66]`, `turn_river_max_raises: 1`, `flop_iterations: 200`, `flop_runouts: 240`.

---

## 2. Verification & Commands

All commands run from `C:\Users\pluka\.t3\projects\poketext\desktop` (`CARGO_TARGET_DIR=target-qb`):

1. **`cargo test -p poketext-engine --release`**: **51 / 51 passed** (24 unit including 6 new 2-street Turn→River game-theory tests + 27 fundamentals tests):
   - `stratified_river_selection_covers_textures_deterministically`
   - `two_street_all_in_terminal_conserves_chips_and_dominance`
   - `two_street_nuts_never_fold_and_dead_hands_never_call_facing_turn_bet`
   - `two_street_canonical_flush_draw_differentiates_rivers_and_respects_rake`
   - `two_street_sampled_12_approximates_exact_44_closely`
   - `two_street_exact_44_and_sampled_12_core_invariants`
2. **`cargo clippy -p poketext-engine --all-targets -- -D warnings`**: **0 warnings**.
3. **Large-Scale Release Sweep (`seed 20261220`, `reports/track_i_sweep_seed20261220.json`)**:
   - Command: `target-qb\release\fundamentals-sweep.exe --seed 20261220 --river 4000 --turn 1000 --flop 1000 --router 1000 --preflop --max-combos 50 --extra-every 4 --out reports/track_i_sweep_seed20261220.json`
   - Runtime: **52 s** total (`river 4000`: 2.8 s; `turn 1000` 2-street: 22.3 s; `flop 1000`: 5.5 s; `router 3000`: 8.0 s; `preflop 1,108,640`: 11.5 s).
   - **Hard invariants:**
     - `ev_sum_equals_pot_minus_rake`: **6,000 / 6,000** (0 violations)
     - `exploitability_non_negative`: **6,000 / 6,000** (0 violations)
     - `nuts_never_fold`: **7,831 / 7,831** (0 violations)
     - `dead_hand_never_calls`: **7,483 / 7,483** (0 violations)
     - `rake_never_more_calls_call_or_fold`: **1,950 / 1,950** (0 violations)
     - `rnr_p0_equals_gto`: **1,500 / 1,500** (0 violations)
     - `exploitability_below_target.flop`: **1,000 / 1,000** (0 violations — 200-iter flop eliminated the previous 0.08% tail)
     - `exploitability_below_target.river`: **4,000 / 4,000** (0 violations)
     - `exploitability_at_400_below_target` (R/T/F): **1,500 / 1,500** (0 violations)
     - `exploitability_below_target.turn` (160 iters): **998 / 1,000** (2 spots finished at `0.356%` and `0.360%` vs `0.350%`; 100% `< target` by 400 iters)
     - `router_*` (3,000 decisions across R/T/F) & `preflop_*` (1,108,640 decisions): **0 violations**.

---

## 3. Release Performance (`engine-bench`)

| Benchmark (`target-qb\release\engine-bench.exe`) | 1T CPU | MT Wall |
|---|---:|---:|
| `river 100x100` | 0.069 ms | 0.068 ms |
| `turn 100x100` | 1.096 ms | 0.767 ms |
| `flop 100x100 sampled/180` | 5.102 ms | 1.581 ms |
| `flop 100x100 exact` | 23.810 ms | 4.697 ms |
| `river solve 120x120 200it` | 19.231 ms | 19.496 ms |
| `turn solve 100x100 120it (1-street)` | 15.152 ms | 15.627 ms |
| **`turn 2-street (12 runouts, 50x50, 80it)`** | **162.500 ms** | **156.353 ms** |
| **`turn 2-street (exact 44 runouts, 40x40, 100it)`** | **650.000 ms** | **655.788 ms** |
| **`flop solve default (200it, 240r, no cache)`** | **17.780 ms** | **13.126 ms** |
| `router decide river (default config)` | 54.688 ms | 49.747 ms |
