# Track Q2: second-pass optimization of `poketext-core` and `poketext-engine`

Baseline: `87d5f1f` (v1.1.0, after Track P1). Host: Ryzen 7 5700U (Zen 2, 8 cores / 16 threads, 2 x 4 MB L3), Windows 11, GNU toolchain.

## Summary

- **Every engine output is bit-identical to the baseline**: hand scores, equities, matrices, solves, ranges, grids, preflop and router decisions.
- **Large gains** in hand evaluation (3.0x), equity matrices (2.5x to 5.5x MT, up to 13.7x 1T), flop solves and flop router decisions (about 2x), and preflop (1.8x, or 14x through a new allocation-free call).
- **The iteration loop did not get faster.** River solves and 2-street turn solves are unchanged on one thread. Multi-threaded 2-street solves gain 1.13x to 1.20x on average.
- **The two turn exploitability misses remain.** Their cause is known and a two-constant fix is measured below. It is not applied because it fails the "0 hard violations" gate; that is a decision for the owner (see "Turn exploitability misses").

## Targets

| Target | Result (average, MT unless noted) | Met |
|---|---|---|
| Evaluator 200M to 500M+ hands/s | 338M/s on the bench hand, 316M/s on 50,000 random hands (1T: 123M/s and 67M/s) | yes MT, no 1T |
| Preflop 338 decisions < 0.15 ms | `evaluate` 0.355 ms; new `lookup` 0.044 ms | only through `lookup` |
| Turn 2-street, 12 rivers, < 4 to 5 ms MT | 5.44 ms, best 4.43 ms | **no** (best run only) |
| Turn 2-street, 12 rivers, 7 to 8 ms 1T | 9.47 ms, best 8.87 ms | **no** |
| Exact 44 rivers < 10 to 12 ms MT | 13.0 ms, best 10.8 ms | **no** (best run only) |
| Remove or reduce the 2 / 1,000 turn misses | Cause found, fix not applied | **no** |

## Benchmarks

`engine-bench --release`, old and new binaries run alternately on a quiet host. Values are ms; "avg" is the median over rounds of each round's average, "best" is the fastest single run of all rounds.

### Default threads, wall time (5 rounds each)

| Row | Old avg | New avg | Speedup | Old best | New best | Speedup |
|---|---:|---:|---:|---:|---:|---:|
| 7-card evaluation (M hands/s) | 112.5 | 338.4 | 3.01x | 115.8 | 353.3 | 3.05x |
| river 100x100 | 0.025 | 0.010 | 2.50x | 0.019 | 0.007 | 2.71x |
| turn 100x100 | 0.219 | 0.047 | 4.66x | 0.148 | 0.043 | 3.44x |
| flop 100x100 sampled/180 | 0.505 | 0.092 | 5.49x | 0.416 | 0.084 | 4.95x |
| flop 100x100 exact | 2.221 | 0.473 | 4.70x | 1.712 | 0.331 | 5.17x |
| river solve 120x120 200it | 1.679 | 1.474 | 1.14x | 1.428 | 1.411 | 1.01x |
| turn solve 1-street 120it | 2.247 | 1.454 | 1.55x | 1.737 | 1.355 | 1.28x |
| turn 2-street, 12 rivers | 6.142 | 5.439 | 1.13x | 4.614 | 4.425 | 1.04x |
| turn 2-street, exact 44 | 15.599 | 13.000 | 1.20x | 13.092 | 10.760 | 1.22x |
| flop solve 80it | 2.554 | 1.209 | 2.11x | 1.817 | 1.116 | 1.63x |
| flop solve default | 2.683 | 1.228 | 2.18x | 2.060 | 1.157 | 1.78x |
| preflop evaluate, 338 decisions | 0.628 | 0.355 | 1.77x | 0.586 | 0.342 | 1.71x |
| preflop lookup, 338 decisions (new row) | n/a | 0.044 | n/a | n/a | 0.042 | n/a |
| 50k random 7-card hands (new row) | n/a | 0.158 | n/a | n/a | 0.088 | n/a |
| router flop | 4.125 | 2.214 | 1.86x | 3.446 | 2.137 | 1.61x |
| router turn | 8.723 | 8.441 | 1.03x | 7.093 | 6.739 | 1.05x |
| router river | 3.808 | 3.637 | 1.05x | 3.472 | 3.398 | 1.02x |

### `RAYON_NUM_THREADS=1`, CPU time (4 rounds each; "best" is wall time)

| Row | Old CPU | New CPU | Speedup | Old best | New best | Speedup |
|---|---:|---:|---:|---:|---:|---:|
| 7-card evaluation (M hands/s) | 51.0 | 120.0 | 2.36x | 61.5 | 135.9 | 2.21x |
| river 100x100 | 0.025 | 0.009 | 2.78x | 0.019 | 0.007 | 2.71x |
| turn 100x100 | 0.213 | 0.046 | 4.63x | 0.149 | 0.043 | 3.47x |
| flop 100x100 sampled/180 | 0.863 | 0.089 | 9.64x | 0.707 | 0.084 | 8.42x |
| flop 100x100 exact | 5.236 | 0.387 | 13.53x | 3.754 | 0.289 | 12.99x |
| river solve 120x120 200it | 1.562 | 1.453 | 1.08x | 1.411 | 1.391 | 1.01x |
| turn solve 1-street 120it | 1.871 | 1.416 | 1.32x | 1.590 | 1.360 | 1.17x |
| turn 2-street, 12 rivers | 9.434 | 9.524 | 0.99x | 8.878 | 8.865 | 1.00x |
| turn 2-street, exact 44 | 36.272 | 38.204 | 0.95x | 33.996 | 34.307 | 0.99x |
| flop solve 80it | 2.618 | 1.343 | 1.95x | 2.273 | 1.133 | 2.01x |
| flop solve default | 2.778 | 1.228 | 2.26x | 2.527 | 1.153 | 2.19x |
| preflop evaluate, 338 decisions | 0.637 | 0.374 | 1.70x | 0.589 | 0.335 | 1.76x |
| preflop lookup, 338 decisions (new row) | n/a | 0.043 | n/a | n/a | 0.041 | n/a |
| 50k random 7-card hands (new row) | n/a | 0.736 | n/a | n/a | 0.553 | n/a |
| router flop | 5.849 | 2.306 | 2.54x | 4.320 | 2.134 | 2.02x |
| router turn | 15.152 | 15.877 | 0.95x | 15.097 | 15.270 | 0.99x |
| router river | 3.734 | 3.832 | 0.97x | 3.498 | 3.431 | 1.02x |

The 0.95x to 0.97x averages are not reproduced by the best runs or by an in-process test that alternates single old and new solves (best runs: 12 rivers 8.83 to 8.86 ms, exact 44 33.5 to 33.8 ms). Read them as "unchanged".

## What changed

**`cards.rs`.** All tables are compile-time constants. A set of cards is one additive `u64` key, so callers scoring many hands on one board add the board once. Parsing and naming use static tables (`card_from_str` 48 to 1.4 ns, new `canonical_hand_label` 1.8 ns). `estimate_equity` takes 25.6 instead of 58.9 us for 250 samples on a flop against a range, with the same random stream.

**`native.rs`.** Runouts are ranked once per hand and compared row by row with AVX2. This is where the matrix, flop-solve and router-flop gains come from. The work is now small enough that the turn and sampled-flop matrices no longer wake the thread pool.

**`preflop.rs`.** Tables compile to `[f64; 169]` on first use and are addressed by enum and hand index. `PreflopEngine::lookup` returns the decision without heap allocation and the router uses it. `evaluate` wraps it; what remains is mostly building the public `BTreeMap<String, f64>` and JSON output.

**Solver (`subgame_cfr`, `flat.rs`, `turn_two_street.rs`, `team.rs`).** DCFR discounts come from a shared table, strategy normalizers are computed once per update, blocker maps are shared between rivers, and river setup and strategy averaging run on the solver team.

**`grid.rs`, `narrow_range`.** Index-based sums and the shared board scorer. The 13x13 grid takes 0.18 instead of 0.24 ms.

**API.** Existing items keep their signatures and types. New public items: `card_key`, `evaluate_key`, `flush_score`, `RankCounts`, `card_label`, `canonical_hand_index`, `canonical_hand_label`, `HAND_LABELS`, `GameState::position_label`, `PreflopEngine::lookup`, `PreflopLookup`, `ActionValues`.

## Why the 2-street solver did not get faster

A single-thread profile of the 12-river solve has no dominant hot spot: terminals 3.6 ms, backward 1.8, forward 1.4, evaluation 0.5, setup 0.3, the rest spread out. The kernels are already vectorized and limited by L2 and memory traffic. `powf` was never a measurable cost.

Tried and dropped because they did not help: a single-pass terminal sweep, splitting terminal batches, flushing denormals, padded and block-owned team state (5% better best case, 4 to 5% worse median on 44 rivers), other team sizes, and ideal-processor hints.

Pinning each team member to its own physical core did help (about 15 to 18% on 12 rivers), because helpers often land on the hyper-thread of a busy core. It is not included: it changes the affinity of threads in the shared Rayon pool through Windows calls, and a thread left pinned would slow the whole app.

## Turn exploitability misses

`turn:353` (0.376%) and `turn:488` (0.416%) reproduce exactly. They are not a precision problem. Both spots converge slowly: at the 160-iteration cap they are still falling, pass 0.35% by iteration 180, and reach 0.009% and 0.007% at 800.

The 2-street defaults `dcfr_beta = -100, dcfr_gamma = 2` clear negative regrets, which allows late regret flips. `dcfr_beta = 0, dcfr_gamma = 4` halves them instead. Both schedules cost the same per iteration. Measured on seeds other than the prescribed one:

| Turn sample | Metric | Current | `beta 0, gamma 4` |
|---|---|---:|---:|
| 8,000 audit spots, target 0.35% | above target | 5 | 1 |
| | average iterations | 63.3 | 56.8 |
| 1,500 audit spots, fixed 160 iterations | above target | 10 | 0 |
| | worst exploitability | 0.809% | 0.267% |
| 3,000 router states, target 0.35% | above target | 42 | 22 |
| | average iterations | 66.1 | 60.7 |

On the prescribed sweep it removes both misses and all 12 turn `step_monotone` notes. It also turns 2 of 334 `rake_never_more_calls_call_or_fold.turn` checks red (`turn:368`, `turn:656`; worst 0.019, tolerance 0.010). That check is not informational, so **the schedule was not adopted**.

The evidence suggests the check, not the schedule, is at fault:

- On 53,092 independent checks the current schedule fails 11 and the new one 15, which is within noise. The current schedule passes the prescribed sweep partly by luck.
- Solving down to 0.05% exploitability does not lower the failure rate.
- `turn:656`, solved by *either* schedule to 0.00001%, really calls more when rake rises (22.85% to 24.04%). `turn:368` is early-stopping noise.
- The audit's argument assumes the defender can only fold or call. In a 2-street solve a turn call continues into raked river betting, so it does not carry over.

**Decision needed:** adopt the two constants in `TurnTwoStreetConfig::default()` and make this check informational for 2-street turns, or keep the current state. If adopted, the reference solver in `two_street_dense_f32_parity_pruning_and_oop_ip_symmetry` must also take its negative-regret factor from the config; it hard-codes 0.

## Verification

| Check | Result |
|---|---|
| `cargo test -p poketext-core -p poketext-engine --release` | 78 passed (10 core, 38 engine, 28 fundamentals, 2 preflop parity), 0 failed |
| `cargo clippy -p poketext-core -p poketext-engine --all-targets -- -D warnings` | 0 warnings |
| `cargo check` of tables, storage, study, desktop, bench | clean |
| Evaluator against the old one | 2,598,960 five-card hands (all) and 10,000,000 random 6/7-card hands: 0 differences |
| Preflop against the old engine | 22,916,400 decisions: 0 differences |
| Equity matrices | 600 boards on each of 3 streets: 0 differences |
| Postflop ranges / solver JSON / router | 9,000 states / 600 solves / 360 decisions: 0 differences |

The committed tests keep the evaluator check (exhaustive 5-card, 4,000,000 random 6/7-card hands) and a preflop check against the original string-keyed code (`tests/preflop_parity.rs`, over 1,000,000 decisions plus incomplete and malformed custom tables). The comparisons with the old binaries used a scratch harness that is not committed.

### Fundamentals sweep

`fundamentals-sweep --seed 20261220 --river 4000 --turn 1000 --flop 1000 --router 1000 --preflop --max-combos 50 --extra-every 4`. The JSON reports of the old and new binaries are identical except for latency and elapsed time.

| Check with failures | Evaluated | Old | New |
|---|---:|---:|---:|
| `exploitability_below_target.turn` (worst 0.416%) | 1,000 | 2 | 2 |
| `info_exploitability_step_monotone.river` | 1,000 | 15 | 15 |
| `info_exploitability_step_monotone.turn` | 250 | 12 | 12 |
| Total | | 29 | 29 |

There are 0 structural violations; all other checks pass. The two exploitability misses are the known ones discussed above.
