# Track P1: engine turbo

General speed-up of `poketext-engine` for Solver Lab, study reviews, the simulator, arena benchmarks and every live decision. Baseline is `6a9e35d`.

## Result

- Every performance target in the brief is met.
- River, flop and turn solves are 2.4-5.3x faster in wall time and 2.0-5.1x faster on a single thread, so outer Rayon loops (benchmarks, sweeps) gain as well.
- Tests, clippy and downstream checks pass.
- **One gate is not met literally:** the prescribed `fundamentals-sweep` reports 2 `exploitability_below_target.turn` misses in 1,000 turn spots, where the baseline has 0 on that seed. Over 50,000 other spots the new engine missed 61 times and the baseline 49, a difference within chance. See [Fundamentals sweep](#fundamentals-sweep).

| Target | Before | After | Goal |
|---|--:|--:|--:|
| 2-street turn, 12 rivers, MT | 21.4 ms | **6.3 ms** (best 5.4) | 5-7 ms |
| 2-street turn, exact 44 rivers, MT | 80.4 ms | **15.2 ms** (best 14.4) | 12-18 ms |
| River solve 120x120 | 8.0 ms | **1.6 ms** (5.0x) | 2.5-5x |
| `router decide river` | 21.6 ms | **3.9 ms** | < 6-8 ms |

## Benchmarks

Host: Ryzen 7 5700U (8 cores / 16 threads, 15 W). Old and new binaries were run alternately, twice each, once the host was below 25 % load; `avg` and `best` are the better of the two runs, in ms. MT = default pool, 1T = `RAYON_NUM_THREADS=1`.

The "before" binary is the baseline engine built with the updated `engine-bench.rs`, because the flop and turn `router decide` rows and the `best` column did not exist before.

| row | MT avg before | MT avg after | x | MT best before→after | 1T avg before | 1T avg after | x | 1T best before→after |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| river 100x100 | 0.024 | 0.026 | 0.9× | 0.016 → 0.016 | 0.024 | 0.023 | 1.0× | 0.016 → 0.016 |
| turn 100x100 | 0.400 | 0.226 | 1.8× | 0.295 → 0.168 | 0.483 | 0.197 | 2.5× | 0.357 → 0.149 |
| flop 100x100 sampled/180 | 0.758 | 0.521 | 1.5× | 0.632 → 0.421 | 2.889 | 0.927 | 3.1× | 1.960 → 0.717 |
| flop 100x100 exact | 2.231 | 2.220 | 1.0× | 1.987 → 1.889 | 12.225 | 5.292 | 2.3× | 10.977 → 4.151 |
| river solve 120x120 200it | 7.985 | 1.603 | 5.0× | 7.640 → 1.423 | 8.085 | 1.578 | 5.1× | 7.549 → 1.428 |
| turn solve 100x100 120it (1-street) | 6.955 | 2.439 | 2.9× | 6.552 → 1.913 | 7.164 | 2.126 | 3.4× | 6.361 → 1.662 |
| turn 2-street (12 runouts, 50x50, 80it) | 21.353 | 6.324 | 3.4× | 20.295 → 5.405 | 21.387 | 9.962 | 2.1× | 20.501 → 9.436 |
| turn 2-street (exact 44 runouts, 40x40, 100it) | 80.415 | 15.189 | 5.3× | 75.573 → 14.443 | 78.263 | 39.847 | 2.0× | 75.101 → 37.144 |
| flop solve 100x100 80it (no cache) | 6.525 | 2.481 | 2.6× | 6.036 → 1.920 | 8.190 | 2.974 | 2.8× | 7.003 → 2.346 |
| flop solve default (200it, 240r, no cache) | 6.629 | 2.759 | 2.4× | 6.147 → 2.395 | 8.713 | 3.052 | 2.9× | 7.262 → 2.609 |
| preflop evaluate 338 decisions | 0.652 | 0.670 | 1.0× | 0.592 → 0.600 | 0.645 | 0.659 | 1.0× | 0.582 → 0.589 |
| router decide flop (default config) | 11.977 | 4.380 | 2.7× | 10.669 → 3.894 | 13.725 | 5.997 | 2.3× | 11.893 → 4.702 |
| router decide turn (default config) | 35.488 | 9.187 | 3.9× | 34.416 → 8.434 | 35.043 | 17.702 | 2.0× | 34.026 → 16.727 |
| router decide river (default config) | 21.635 | 3.888 | 5.6× | 20.709 → 3.664 | 21.096 | 4.213 | 5.0× | 20.643 → 3.614 |

Not improved: `river 100x100` and `preflop evaluate` are unchanged within noise. `flop 100x100 exact` costs less than half the CPU, but its MT wall time did not move.

These numbers need a quiet host. While other agents were saturating the machine, the same binary varied by up to 4x.

## What changed

**Flat DCFR+ engine (`subgame_cfr/flat.rs`).** Iterations run on contiguous 32-byte aligned `f32` arenas in three non-recursive passes: reaches down, all terminals at once, values and regrets up. Terminals are batched 8 or 16 at a time as SIMD lanes through the card-removal / rank sweep, which needs no gathers. AVX2+FMA is selected at runtime; a portable version of the same code covers other CPUs. Exploitability, EVs and action EVs are still computed in `f64` on the average strategy. Best response and EV now share one pass.

**2-street turn (`turn_two_street.rs`).** Both streets use that engine. All river subtrees behind one river card are solved together, so they share its hand ranks and fill the SIMD lanes. This replaced about 1,000 lines of separate dense kernels.

**Single-query parallelism (`team.rs`).** One traversal is only about 70 us of work, and a Rayon fork-join per traversal made more threads *slower* (6.7 ms at 4 threads, 17 ms at 16). A small team of pool threads now stays with the solve. The calling thread always works too and only waits for items already started, so a busy pool cannot stall it.

- Used only outside a Rayon pool and with at least 8 rivers; inside outer loops a solve stays single-threaded.
- About one member per three rivers, at most one per physical core. More did not help: this CPU lowers its clock as cores wake up.
- Results are bit-identical for any team size (tested with 1, 2 and 7).

**Equity matrices (`native.rs`).** Runouts are scored once per distinct rank pair and compared as `i16` ranks. Output is bit-identical to brute force (tested).

**Preflop / ranges (`preflop.rs`).** Fewer allocations in range parsing and narrowing.

The brief attributed about 12 ms of `router decide river` to work outside the solver. Profiling showed otherwise: range estimation takes 0.12 ms and range preparation about 0.4 ms. The rest is DCFR+ on 220x220 combos, so the gain there comes from the solver.

## Accuracy against the baseline

550 random spots (rake, RNR, all seats, 25/50/90 combos), each solved by both engines with identical settings, at 200 iterations:

| Street | EV difference, median / max (% pot) | Mean exploitability before -> after (% pot) |
|---|--:|--:|
| River (300) | 2e-8 / 0.067 | 0.0117 -> 0.0110 |
| Turn (150) | 1e-6 / 0.017 | 0.0138 -> 0.0137 |
| Flop (100) | 9e-10 / 0.003 | 0.0037 -> 0.0036 |

The engines are not bit-identical to each other. Where a hand is indifferent, `f32` rounding can settle on a different, equally good mix. The reported EV of an action that a hand practically never takes can therefore differ a lot (up to 23 % of the pot), because no strategy was trained behind it. For actions a hand takes at least 1 % of the time, the 99th percentile difference is at most 0.24 % of the pot and the maximum 3.8 %.

## Verification

| Check | Result |
|---|---|
| `cargo test -p poketext-engine --release` | 63 passed, 0 failed (35 unit, 28 fundamentals) |
| `cargo clippy -p poketext-engine --all-targets -- -D warnings` | 0 warnings |
| `cargo check -p poketext-bench` | 0 errors |
| `cargo check -p poketext-desktop` | 0 errors |

New tests: flat engine vs the original `f64` recursion (AVX2 and portable), 2-street solve vs the original `f64` recursion, team-size bit equality, equity matrices vs brute force, and the helper team (exactly-once execution, panics, occupied pool). The original recursions are kept as test-only references.

### Fundamentals sweep

`fundamentals-sweep --seed 20261220 --river 4000 --turn 1000 --flop 1000 --router 1000 --preflop --max-combos 50 --extra-every 4` takes 13.8 s (19.4 s before).

- 0 violations in chip conservation, non-negative exploitability, `nuts_never_fold`, `dead_hand_never_calls`, `rake_never_more_calls`, `rnr_p0_equals_gto`, preflop monotonicity, action legality and everything else that is structural.
- `exploitability_below_target.turn`: **2 / 1,000** (`turn:353` 0.376 %, `turn:488` 0.416 %, target 0.35 % at the 160-iteration cap). The baseline has 0 on this seed. Both spots are below target at 400 iterations.
- The remaining 27 reported "violations" are `info_exploitability_step_monotone` rows, which are informational; the baseline has 26.

To tell a regression from chance, both engines ran the same 50,000 other turn spots:

| Sample | Baseline misses | New misses |
|---|--:|--:|
| 10,000 spots | 4 | 12 |
| 40,000 further spots | 45 | 49 |
| Total | 49 | 61 |

The first sample looked worse, which is why the larger second one was run; there the engines are level. The total difference is not statistically significant (p about 0.25), but a small effect cannot be excluded. Roughly one miss per 1,000 turn spots is normal for either engine. Nothing was tuned to make the prescribed seed pass. If the target should hold more strictly, raising `turn_iterations` above 160 is now affordable.
