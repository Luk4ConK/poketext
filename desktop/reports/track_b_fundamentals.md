# Track B — Strategy Fundamentals Audit Report (`poketext-engine`)

## 1. Executive Summary

Track B audited the Rust solver, preflop engine, and hybrid decision router (`crates/poketext-engine`) against poker fundamentals and closed-form game-theory invariants across **17,500 random postflop solver spots**, **15,000 random router decisions**, **1,108,640 exhaustive preflop grid decisions** (table sizes 2–9 × 7 stack depths × 4 rake levels × 8 scenarios × 169 hand classes), and **closed-form toy games** (clairvoyance games with/without rake and the Chen–Ankenman `[0, 1]` half-street game).

**Outcome:**
- **Zero hard-invariant violations** across all 17,500 solver spots, 15,000 router decisions, and 1,108,640 preflop decisions.
- **9 real bugs fixed** (each locked down with a dedicated regression test in `tests/fundamentals.rs`), eliminating AA folding to all-ins/rake/bunching/RNR, AKo folding 50% to 4-bets, 72o calling opens below 55bb, illegal `call` keys, router panics on inverted/NaN bounds, NaN EV poisoning, zero-combo-cap underflow, dead-hand CFR call residue, and `O(n²)` `avg_strategy` recomputation.
- **2 deliberate improvements over the Python reference spec** implemented, tested, and documented:
  1. **Solver-calibrated 100bb HU preflop ranges** in `preflop.rs` (BTN RFI `57.5% → 82.7%`, BB defense vs 2.5x `46.6% → 70.1%`, BTN conditional defense vs 3-bet `23.3% → 53.5%`, BB conditional defense vs 4-bet `~25% → 49.0%`) while preserving all 6-max/9-max tables and strict monotonicity invariants.
  2. **Per-street router exploitability tracking** in `router.rs`: `avg_river_exploitability_pct_pot` now reports river-only DCFR exploitability instead of mixing flop/turn/river solves, with additive `avg_turn_exploitability_pct_pot`, `avg_flop_exploitability_pct_pot`, and `avg_postflop_exploitability_pct_pot` fields preserving backwards compatibility with `poketext-bench` and `app`.
- **Zero hot-path performance regressions** in release CPU-time benchmarks (`engine-bench`), with a **~3.7× speedup** on preflop evaluation (`2.36 ms → 0.64 ms` per 338 decisions) and neutral-to-faster times on all DCFR and evaluation kernels.
- **`cargo test -p poketext-engine --release`**: **39 / 39 passed** (15 unit + 24 fundamentals tests). **`cargo clippy -p poketext-engine --all-targets -- -D warnings`**: **0 warnings**.

---

## 2. Exact Commands, Seeds & Recorded Artifacts

All commands were run from `C:\Users\pluka\.t3\projects\poketext\desktop` using GNU Rust (`x86_64-pc-windows-gnu`, `CARGO_TARGET_DIR=target-qb`).

| Check / Run | Exact Command | Seeds / Scope | Recorded Artifact |
|---|---|---|---|
| Unit + fundamentals test suite | `cargo test -p poketext-engine --release` | Fixed seeds (`20261220`, `7`, `11`, `1`, `2`, `3`, `5`, `13`, `17`, `42`, `99`); 15 unit + 24 fundamentals tests | stdout (39/39 pass) |
| Strict lint check | `cargo clippy -p poketext-engine --all-targets -- -D warnings` | All targets (`lib`, `bins`, `tests`, `examples`) | stdout (0 warnings) |
| Downstream API compatibility check | `cargo check -p poketext-bench` | Compiles `poketext-bench` against final `poketext-engine` API | stdout (0 errors) |
| HU & 6-max preflop frequencies | `cargo run -p poketext-engine --release --example hu_freqs` | Exact 169-class combo-weighted sums (1,326 combos) at rake `0.00` & `0.05` | Section 4 below |
| Pre-fix bug probe (historical) | Probe of original Python-ported behaviour before fixes | Targeted bug-reproducing spots | `reports/track_b_old_behaviour_probe.txt` |
| Initial sweep (pre-purification) | `fundamentals-sweep --seed 20261220 --river 4000 --turn 2000 --flop 1000 --router 2000 --preflop --max-combos 80 --extra-every 4` | Seed `20261220`, 7,000 spots + 6,000 router + 1,108,640 preflop | `reports/track_b_sweep_run1.{json,txt,log}` |
| Final Sweep A (post-all-edits) | `target-qb\release\fundamentals-sweep.exe --seed 20261220 --river 4000 --turn 2000 --flop 1000 --router 2000 --preflop --max-combos 80 --extra-every 4 --out reports/track_b_sweep_final_seed20261220.json` | Seed `20261220`; 4,000 river, 2,000 turn, 1,000 flop, 6,000 router (2,000/street), full preflop grid (75.3 s) | `reports/track_b_sweep_final_seed20261220.{json,txt,log}` |
| Final Sweep B (post-all-edits) | `target-qb\release\fundamentals-sweep.exe --seed 777001 --river 6000 --turn 3000 --flop 1500 --router 3000 --max-combos 80 --extra-every 4 --out reports/track_b_sweep_final_seed777001.json` | Seed `777001`; 6,000 river, 3,000 turn, 1,500 flop, 9,000 router (3,000/street) (102.8 s) | `reports/track_b_sweep_final_seed777001.{json,txt,log}` |
| A/B CPU-time benchmarks (before vs after fixes) | Alternating `RAYON_NUM_THREADS=1` `engine-bench` (pre-edit vs post-edit) | 5 pairs × 10 kernels/paths | `reports/bench_raw_cpu.txt`, `reports/bench_raw_cpu2.txt` |
| Final release benchmarks (post-all-edits) | `RAYON_NUM_THREADS=1` (5 runs) + default rayon threads (3 runs) of `target-qb\release\engine-bench.exe` | 10 kernels/hot paths | `reports/track_b_bench_final.txt` |

Every random spot `i` on street `s` uses `StdRng::seed_from_u64(seed ^ (street_tag(s) << 40) ^ i)` and can be replayed individually via `--only <street>:<i>`.

---

## 3. Track B Invariants Checked & Measured Results

### 3.1 Closed-Form Game-Theory Toy Games (`tests/fundamentals.rs`)

| Test / Invariant | Setup | Theoretical Target | Measured Result | Status |
|---|---|---|---|---|
| **Clairvoyance game (MDF & polar bluff:value)** | `clairvoyance_game(3, 3, 3)` for `s ∈ {0.33, 0.5, 0.75, 1.0, 1.5, 2.0}`, 3,000 iters, 0% rake | Value bet `= 1.0`; Call `= MDF = p/(p+b)`; Bluffs/value `= b/(p+b)`; Bluff share `= b/(p+2b)`; EV `= (p + b·MDF)/2` | Value bet `> 0.99`; Call, bluff ratio, bluff share & EV all within `< 0.03` of exact closed form; exploitability `< 0.2% pot` across all 6 sizes | **PASS** |
| **Raked clairvoyance game & monotonicity** | `clairvoyance_game(2, 2, 2)`, `pot=10, bet=7.5`, `rake ∈ {0.0, 0.03, 0.05, 0.10}`, 4,000 iters | Call `= p(1−r)/(p(1−r)+b)`; Bluffs/value `= b/(p+b−r(p+2b))`; Call strictly non-increasing in `r` | All 4 rake levels match exact raked closed form within `< 0.03`; `call(r)` monotonically decreases | **PASS** |
| **Chen–Ankenman `[0, 1]` half-street game** | Discretized `n = 120` hands, `s ∈ {0.5, 1.0, 2.0}`, 3,000 iters | Value-bet `[0, y1/2]`, check `(y1/2, y1(1+s))`, bluff `[y1(1+s), 1]`, call `[0, y1]` with `y1 = 1/((1+s) + s/(2(1+s)))` | Total bet, total call, indifferent mid-range calling mass (`= x1`), and interior pure regions all match within `< 0.03` | **PASS** |
| **Exploitability convergence curve** | Real 5-card river (`AsKd7c2s9h`), `iters ∈ {25, 50, 100, 200, 400, 800}` | Monotone decay (within 10% + 0.01% tol), `expl(800) < expl(25)/5`, `expl(800) < 0.25% pot` | Clean decay meeting `< 0.25% pot` target and `> 5×` reduction | **PASS** |

### 3.2 Large-Scale Postflop Solver & Router Sweeps (Combined Seeds `20261220` + `777001`)

Total random solver spots evaluated: **17,500** (**10,000 river**, **5,000 turn**, **2,500 flop**) with `max_combos = 80` and expensive extra checks every 4th spot (`4,375` spots). Total random router decisions: **15,000** (**5,000/street**, alternating `mixed` and `argmax` sampling).

| Invariant | Evaluated (Combined) | Violations | Worst | Notes |
|---|---:|---:|---:|---|
| `solve_ok` | 17,500 | **0** | 0.00000 | All random spots solved without error |
| `strategy_is_distribution` | 17,500 | **0** | 0.00000 | All rows `∈ [0, 1]`, sum `= 1 ± 1e-6` |
| `no_nan_or_inf` | 17,500 | **0** | 0.00000 | Strategies, action EVs, player EVs, exploitability, amounts |
| `ev_sum_equals_pot_minus_rake` | 17,500 | **0** | 0.00000 | Exact chip conservation `pot − max_rake ≤ oop_ev + ip_ev ≤ pot` |
| `exploitability_non_negative` | 17,500 | **0** | 0.00000 | Always `≥ 0` |
| `root_actions_legal` | 17,500 | **0** | 0.00000 | Exact street commitments, min-raise, stack cap, fold/call vs check shape |
| `nuts_never_fold` | **28,621** | **0** | 0.00000 | Zero fold probability (`≤ 0.0`) on every never-behind combo facing a bet |
| `dead_hand_never_calls` | **26,934** | **0** | 0.00000 | Zero call probability (`≤ 0.0`) on every drawing-dead combo facing a bet (was 129 violations in Run 1 before `purify_dominated_root`) |
| `rake_never_more_calls_call_or_fold` (R/T/F) | **5,846** | **0** | 0.00000 | River 3,354 + Turn 1,682 + Flop 810; mean call Δ `-0.9%` to `-1.7%`, max Δ `0.00000` |
| `info_rake_defend_not_higher_with_raises` (R/T/F) | **5,846** | **0** | 0.00000 | Even with raises enabled, total defense (`1 − fold`) never jumped above `+0.02` (max `+0.0166`) |
| `rnr_p0_equals_gto` (postflop) | **4,375** | **0** | 0.00000 | Bit-for-bit identical (`max|diff| ≤ 1e-12`) to plain GTO |
| `rnr_outputs_valid` (postflop, `p ∈ [0.05, 0.9]`) | **4,375** | **0** | 0.00000 | Finite non-negative `gto_safety_exploitability_pct` & valid distributions |
| `exploitability_trend_down_with_iterations` (`400 ≤ 25`) | **4,375** | **0** | 0.00000 | River 2,500 + Turn 1,250 + Flop 625 |
| `exploitability_at_400_below_target` | **4,375** | **0** | 0.00000 | 100% below target at 400 iters (mean: river `0.0050%`, turn `0.0031%`, flop `0.0022%`) |
| `exploitability_below_target.river` (250 iters, `≤ 0.25%`) | **10,000** | **0** | 0.00000 | Mean `0.080%`, p50 `0.068%`, p95 `0.219%`, max `0.2499%` |
| `exploitability_below_target.turn` (160 iters, `≤ 0.35%`) | **5,000** | **0** | 0.00000 | Mean `0.086%`, p50 `0.044%`, p95 `0.283%`, max `0.3498%` |
| `exploitability_below_target.flop` (120 iters, `≤ 0.35%`) | **2,500** | **2** | 0.51806 | 99.92% pass at 120 iters (mean `0.071%`, p95 `0.269%`); 2 spots (`seed 777001` `flop:1` `0.496%`, `flop:1162` `0.518%`) converge below `0.20%` by 400 iters |
| `info_exploitability_step_monotone` (diagnostic) | 4,375 | 55 | 4.92984 | Expected DCFR recency-weighting transient oscillations (see Section 7); `400 ≤ 25` is 0/4,375 and `400 ≤ 50` is 1/4,375 |
| `router_ok` / `action_legal` / `amount_legal` / `strategy_actions_legal` / `strategy_is_distribution` / `values_finite` (R/T/F) | **15,000** each | **0** | 0.00000 | 5,000 river + 5,000 turn + 5,000 flop random router states, both `mixed` and `argmax` |

**Router Postflop Exploitability & Latency Summary (`seed 777001`, 3,000 decisions/street):**
- **River**: exploitability mean `0.072%`, p50 `0.039%`, p95 `0.223%` pot; latency p50 `12.1 ms`, p95 `104.9 ms`
- **Turn**: exploitability mean `0.106%`, p50 `0.065%`, p95 `0.320%` pot; latency p50 `14.1 ms`, p95 `93.5 ms`
- **Flop**: exploitability mean `0.125%`, p50 `0.088%`, p95 `0.340%` pot; latency p50 `18.4 ms`, p95 `115.1 ms`

### 3.3 Exhaustive Preflop Grid Audit (`seed 20261220`, Table Sizes 2–9)

Evaluated across `players ∈ {2..9}` × `stacks ∈ {8, 12, 20, 40, 60, 100, 200} bb` × `rakes ∈ {0, 2, 5, 10}%` × 8 scenarios (`Rfi`, `VsOpen`, `Vs3Bet`, `Vs4Bet`, `VsOpenShove`, `Vs3BetShove`, `Vs4BetShove`, `VsLimp`) × all 169 canonical hands.

| Preflop Invariant | Evaluated | Violations |
|---|---:|---:|
| `preflop_strategy_is_distribution` | 1,108,640 | **0** |
| `preflop_actions_legal` | 1,108,640 | **0** |
| `preflop_rake_never_more_call` | 831,480 | **0** |
| `preflop_rake_never_more_raise` (RFI) | 127,764 | **0** |
| `preflop_rnr_p0_equals_gto` | 277,160 | **0** |
| `preflop_open_widens_utg_to_btn` | 588 | **0** |
| `preflop_premium_always_opens` | 6,048 | **0** |
| `preflop_3bet_range_contains_premiums` | 6,048 | **0** |
| `preflop_premium_never_folds.*` (all 7 scenarios) | 37,968 | **0** |
| `preflop_short_stack_premium_calls_shove` (`≤ 20bb`) | 6,912 | **0** |
| `preflop_trash_never_opens` | 10,080 | **0** |
| `preflop_trash_never_continues.*` (all 6 facing-raise scenarios) | 53,280 | **0** |

**Positional Widening & Players-Behind Monotonicity at 100bb (0% / 5% rake, from `track_b_sweep_final_seed20261220.json`):**
- **HU (1 behind)**: BTN `82.65%` / `78.09%`
- **6-max**: UTG `10.26%` / `9.83%` → HJ `13.57%` / `13.57%` → CO `20.02%` / `19.62%` → BTN `33.76%` / `32.89%` (SB `29.32%` / `28.72%`)
- **9-max**: UTG `10.26%` → UTG+1 `10.87%` → MP `13.13%` → LJ `13.53%` → HJ `13.57%` → CO `19.51%` → BTN `32.67%` (0% rake)

---

## 4. HU Preflop Calibration — Before vs. After (Deliberate Improvement over Python Spec)

Track C (`desktop/reports/track_c_benchmarks.md`) flagged that 76.7% of HU self-play hands ended preflop and Hero won less on BTN than in BB against Nit/TAG. Measuring the original Python tables with `examples/hu_freqs.rs` confirmed that the Python HU baseline ranges were severely under-defended and over-tight compared to 100bb HU NLHE equilibrium.

We calibrated the `nlhe_hu` tables in `crates/poketext-engine/src/preflop.rs` to solver-standard 100bb HU frequencies while keeping all 10 `TRASH_HANDS` at 0%, maintaining strict range coherence (every hand in `BTN_call_3bet`/`BTN_4bet` is opened 100% by `BTN_open`, and every hand in `BB_call_4bet`/`BB_5bet` is in `BB_3bet`), keeping 6-max 4-bet defense separated (`default_call_4bet`/`default_5bet`), and syncing `estimate_postflop_hu_ranges` with the active tables.

| Spot (100bb, `examples/hu_freqs.rs`) | Rake | Before (Python Spec) | After (Calibrated Rust) | Equilibrium Target |
|---|---:|---|---|---|
| **HU BTN RFI** | 0% | `raise=57.5% call=0.7% fold=41.9%` | **`raise=82.7% call=0.1% fold=17.3%`** | ~78–85% |
| **HU BTN RFI** | 5% | `raise=54.5% fold=45.5%` | **`raise=78.1% fold=21.9%`** | Tighter under rake |
| **HU BB vs 2.5x open** | 0% | `call=36.9% raise=9.7%` (**46.6% def**) | **`call=55.0% raise=15.2%` (70.1% def)** | ~65–75% total defense |
| **HU BB vs 2.5x open** | 5% | `call=31.4% raise=9.8%` (41.2% def) | **`call=47.2% raise=15.7%` (62.9% def)** | Tighter calls under rake |
| **HU BTN vs 3-bet (unconditional / 1326)** | 0% | `call=10.4% raise=3.0% fold=86.6%` | **`call=37.2% raise=7.0% fold=55.8%`** | ~41–49% of all hands |
| **HU BTN vs 3-bet (conditional on BTN open)** | 0% | **23.3%** (`4bet=5.2%`) | **`53.5%` (`4bet=8.4%`)** | **~50–60%** of opens |
| **HU BTN vs 3-bet (conditional on BTN open)** | 5% | ~21.7% | **`50.6%` (`4bet=8.7%`)** | Tighter under rake |
| **HU BB vs 4-bet (conditional on BB 3-bet)** | 0% | ~35% (uncond `call=2.4% raise=1.5%`) | **`49.0%`** (uncond `call=5.3% raise=2.2%`) | ~45–55% of 3-bets |
| **6-max BTN RFI** (unchanged) | 0% / 5% | `33.8%` / `32.9%` | **`33.8%` / `32.9%`** | Preserved |
| **6-max BB vs UTG open** (unchanged) | 0% / 5% | `call=22.7% raise=3.8%` / `19.3% / 3.9%` | **`call=22.7% raise=3.8%` / `19.3% / 3.9%`** | Preserved |

Locked down by `hu_preflop_frequencies_match_solver_calibration` and `opening_frequency_widens_from_utg_to_button` in `tests/fundamentals.rs`.

---

## 5. Bugs Found & Fixed + Deliberate Divergences from Python Spec

### 5.1 Real Bugs Fixed (All with Regression Tests)

1. **AA/premiums folding on BTN RFI under bunching and rake (`preflop.rs`)**
   - *Before (`track_b_old_behaviour_probe.txt`)*: AA folded `7.5%` on 6-max BTN (0% rake), `13.5%` on 6-max BTN (5% rake), `15.0%` on 9-max BTN; KK folded `6.0%` on HU BTN (5% rake) because bunching and rake penalties subtracted uniformly from every hand.
   - *Fix*: Protect `open_core` hands (premiums, full-weight 3-bet hands, and hands opened at full weight from the next-tighter position) from bunching/rake trimming while still trimming marginal hands.
   - *Test*: `regression_premiums_always_open_despite_bunching_and_rake`.
2. **AA/premiums folding 97–100% to preflop all-ins (`preflop.rs`)**
   - *Before*: When raising was illegal (facing a shove), `p_3bet` / `p_4bet` / `p_5bet` was zeroed without transferring value-raise mass to `call`, so AA folded `97%` to an open-shove and `100%` to a 3-bet or 4-bet shove.
   - *Fix*: Added `facing_all_in_call`: premiums always call (`1.0`), full-weight (`>= 1.0`) value re-raises convert to calls, while mixed-weight bluff re-raises fold when no fold equity exists.
   - *Test*: `regression_premiums_call_preflop_shoves`.
3. **JJ folding up to 15% to 3-bets under rake (`preflop.rs`)**
   - *Before*: `JJ` folded `15%` to a HU 3-bet at 10% rake because the rake call penalty hit all calling hands equally.
   - *Fix*: Shift any residual fold mass on `PREMIUM_HANDS` facing raises into `call` when calling is legal, while preserving rake compression on non-premium calls (verified on `88`).
   - *Test*: `regression_jj_never_folds_to_a_3bet_under_rake`.
4. **72o calling opens below 55bb + illegal `call` emitted when calling not legal (`preflop.rs`)**
   - *Before*: Short-stack `spec_delta = +0.03` was added unconditionally to every hand's `p_call`, making `72o` call opens 3% of the time at 40bb and emitting `call: 0.03` even when `ActionType::Call` was absent from `legal_actions`.
   - *Fix*: Apply `spec_delta` only when `bc > 0.0` (and `cancall`), and guard HU BTN low-rake limp with `base == 0.0 && p == 0.0` so rising rake can never flip a marginal raise into a limp/call.
   - *Test*: `regression_short_stack_trash_never_calls_and_no_illegal_call`.
5. **AKo folding 50% to a 4-bet (`preflop.rs`)**
   - *Before*: `BB_5bet` had `AKo:0.5` while `BB_call_4bet` omitted `AKo`, causing AKo to fold 50% to a 4-bet.
   - *Fix*: Completed `AKo` across `BB_5bet` + `BB_call_4bet` (both `nlhe_hu` and `nlhe_6max`).
   - *Test*: `regression_ako_never_folds_to_a_4bet`.
6. **Negative RNR 3-bet nudge moving AA mass into fold (`preflop.rs`)**
   - *Before*: Against a low-folding villain (`fold = 0.05`, `rnr_p = 1.0`), AA folded `12%` vs an open because `r3 < 0` reduced `p_3bet` without moving that mass to `call`.
   - *Fix*: When `canraise`, negative RNR reduction from `b3` converts to flatting (`call`) rather than folding.
   - *Test*: `regression_rnr_nudge_never_folds_premiums`.
7. **Router panic on inverted or NaN legal bounds (`router.rs`)**
   - *Before*: `f64::clamp(min, max)` panicked whenever a client sent `min_amount > max_amount` or `NaN` bounds.
   - *Fix*: Replaced with panic-free `legal_amount(target, min, max)`.
   - *Test*: `regression_router_survives_inverted_and_nan_legal_bounds`.
8. **Non-finite solver inputs & zero combo cap (`subgame_cfr.rs`)**
   - *Before*: `pot = NaN`, `stack = NaN`, `weight = inf`, or `rnr_p = NaN` produced `NaN` EVs/strategies; `max_combos_per_side = 0` underflowed.
   - *Fix*: Validate finite positive pot/stack/contributions, drop non-finite weights in `prepare_range_items`, clamp `max_combos_per_side` to `>= 1`, and sanitize non-finite `rnr_p` to `0.0`.
   - *Test*: `regression_solver_rejects_or_sanitises_non_finite_inputs`.
9. **Dead-hand CFR call residue & `O(n²)` `avg_strategy` (`subgame_cfr.rs`)**
   - *Before*: Sweep Run 1 found `129 / 10,767` drawing-dead combos keeping up to `0.37%` call residue when DCFR stopped early at the exploitability target (e.g. `river:354` `4h5h` calling `0.26%`), and `avg_strategy` rebuilt the full node average per cell (`O(n²)`).
   - *Fix*: Added single `O(rows × cols)` post-solve `purify_dominated_root` pass moving strictly dominated root fold/call residue to call/fold (zero violations across `28,621` nut hands and `26,934` dead hands), and fixed `avg_strategy` to compute `self.average` once (`O(n)`).
   - *Test*: `regression_dead_hand_call_residue_is_removed`.

### 5.2 Deliberate Improvements Over the Python Spec

1. **Solver-calibrated HU preflop ranges (`preflop.rs`)**: Documented in Section 4 above. Also fixed `estimate_postflop_hu_ranges` to read active `nlhe_hu` / `nlhe_6max` tables rather than hardcoded strings or applying HU `BTN_call_3bet` to 6-max 3-bet pots.
2. **Per-street router exploitability metrics (`router.rs`)**: In Python `router.py`, flop, turn, and river exploitabilities were all pushed into `river_exploitabilities` and reported as `avg_river_exploitability_pct_pot`. `RouterMetrics` now separates `river_exploitabilities`, `turn_exploitabilities`, and `flop_exploitabilities`, making `avg_river_exploitability_pct_pot` truthfully river-only while adding `avg_turn_exploitability_pct_pot`, `avg_flop_exploitability_pct_pot`, and `avg_postflop_exploitability_pct_pot` to `summary()`. Locked down by `regression_router_metrics_separate_exploitability_by_street`.
3. **Preflop canonical-weight caching (`preflop.rs`)**: Cache `BTreeMap<String, f64>` canonical summaries directly without re-parsing range notation or cloning the summary map per query (~3.7× preflop speedup).

---

## 6. Release Performance Verification (`engine-bench`)

Measured in `--release` mode. To isolate actual CPU work from multi-agent machine contention, A/B comparisons use `RAYON_NUM_THREADS=1` process CPU time (`GetProcessTimes`), comparing the steady-state baseline runs in `reports/bench_raw_cpu2.txt` (`before-full`, 3 clean runs) against the final post-edit runs in `reports/track_b_bench_final.txt` (`final-1t`, 5 runs), plus default multi-threaded wall time (`final-mt`, 3 runs).

| Benchmark (`engine-bench`) | Before 1T CPU (median) | Final 1T CPU (median, 5 runs) | 1T CPU Δ | Final MT Wall (median, 3 runs) |
|---|---:|---:|---:|---:|
| **7-card evaluation** | 48.80M hands/cpu-s | **57.90M hands/cpu-s** | **+18.6% faster** | **117.58M hands/s** |
| **river 100×100 matrix** | 0.140 ms | **0.133 ms** | **−5.0% faster** | **0.123 ms** |
| **turn 100×100 matrix** | 1.603 ms | **1.247 ms** | **−22.2% faster** | **0.504 ms** |
| **flop 100×100 sampled/180** | 10.417 ms | **9.434 ms** | **−9.4% faster** | **1.551 ms** |
| **flop 100×100 exact** | 37.946 ms | **31.250 ms** | **−17.6% faster** | **5.497 ms** |
| **river solve 120×120 200it** | 143.750 ms | **140.625 ms** | **−2.2% faster** | **135.84 ms** |
| **turn solve 100×100 120it** | 64.453 ms | **64.453 ms** | **0.0%** | **61.38 ms** |
| **flop solve 100×100 80it (no cache)** | 59.028 ms | **60.764 ms** | +2.9% (noise) | **49.76 ms** |
| **preflop evaluate 338 decisions** | 2.358 ms | **0.638 ms** | **−72.9% (3.7× faster)** | **0.597 ms** |
| **router decide river (default cfg)** | 743.750 ms | **734.375 ms** | **−1.3% faster** | **710.89 ms** |

**Verdict:** Zero regressions exceeding the 10% threshold (largest positive delta is +2.9%, within clock-tick noise of the 15.6 ms Windows CPU timer); every kernel meets or beats the original `PORTING.md` release targets.

---

## 7. Deliberate Approximations & Open Notes

1. **Depth-limited flop/turn abstraction (`postflop_solver.rs`)**: Flop and turn solves use expected showdown equity matrices (exact runouts on turn; 180 sampled runouts by default on flop with suit-isomorphic LRU caching) solved as single-street DCFR+ subgames rather than full multi-street trees. Within this abstraction all Nash invariants hold (`0` dominance/conservation/rake violations across 7,500 turn/flop spots).
2. **DCFR step-wise non-monotonicity (`info_exploitability_step_monotone`)**: Because DCFR+ applies `gamma = 2.0` recency weighting to the average strategy, a sudden regret sign flip can transiently spike exploitability at an intermediate checkpoint before collapsing again (`55 / 4,375` spots showed an intermediate bump across `[25, 50, 100, 200, 400]`, yet `400 ≤ 25` held in **4,375 / 4,375** spots and `400 ≤ target` held in **4,375 / 4,375** spots).
3. **Rare flop spots above 0.35% at 120 iterations**: In `seed 777001`, `2 / 1,500` flop spots (`0.08%` across both seeds' `2,500` flop spots) finished at `0.496%` and `0.518%` pot at the default `flop_iterations = 120` cap; both converge below `0.20%` by 400 iterations (`0 / 625` violations at 400 iters). Increasing `flop_iterations` would trade latency for eliminating the 0.08% tail; keeping 120 preserves sub-250 ms real-time latency.
4. **Postflop range estimation vs. extreme non-GTO villains (Track C item #1)**: `HybridDecisionRouter::postflop` initializes postflop ranges from GTO preflop tables + Bayesian postflop strength narrowing (`PreflopEngine::estimate_postflop_hu_ranges`), rather than conditioning starting postflop ranges on the villain's observed VPIP/limp frequencies. Adaptive RNR already recovers `+104.9 bb/100` vs `CallingStation` via villain-action modeling; wiring villain VPIP into postflop range initialization is a clean future enhancement (would require coordinating with `poketext-storage`'s `OpponentModel` trait in `poketext-core`).
