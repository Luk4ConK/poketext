# Track A2: Rules engine invariants and large scale fuzzing

## Commands and final verification

Run from `desktop/` in PowerShell with GNU Rust on `PATH`. All Cargo commands below used `CARGO_TARGET_DIR=target-qa2`.

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = 'target-qa2'
cargo test -p poketext-tables --release
cargo clippy -p poketext-tables --all-targets
cargo run -p poketext-tables --example fuzz_tables --profile fuzz -- 659918 1000000 100000 8
cargo run -p poketext-bench --bin bench_tables --release -- 2026 20000 5000 5
```

The final release test command passed all 30 tests: 8 library unit tests, 9 custom-table tests, 5 evaluation tests, and 8 Track A2 invariant tests. Doc tests contained 0 tests. Clippy completed with no warnings.

## Full campaign

The completed run used root seed `659918`, eight Rayon workers, 1,000,000 randomized custom-table hands, and 100,000 duplicate HU deals (200,000 HU hands). Each custom decision selected an action from the current legal action set; aggressive sizes included minimum, maximum/all-in, midpoint, pot-sized, 75%-range, and random legal amounts. Tables used 2–9 seats, uneven stacks, antes, optional straddles, changing rake percent/cap/no-flop-no-drop settings, and lifecycle changes. Every decision received independent legal-bound, raise-reopening, stack, and chip-flow checks. Every finished hand received independent contribution-tier side-pot, eligibility, rake, payout, and showdown checks using `poketext_core::cards::evaluate_hand`.

Exact completed custom campaign counts:

| Check | Count |
| --- | ---: |
| Hands | 1,000,000 |
| Decisions/actions | 7,221,144 |
| Folds / checks / calls | 2,317,433 / 569,564 / 2,318,927 |
| Bets / raises / all-ins | 339,897 / 1,091,060 / 584,263 |
| Decisions with a legal raise | 4,565,596 |
| Closed-raise decisions checked | 178,991 |
| Short all-in raises | 215,960 |
| Showdowns / fold wins | 604,559 / 395,441 |
| Side pots / split pots | 1,055,679 / 47,038 |
| Rake-cap checks / no-flop-no-drop checks | 1,000,000 / 128,157 |
| Net settlement arithmetic residual | −1.2223111411913123e−10 chips |

Lifecycle operations were checked against the external chip ledger after each transfer and between hands. Counts were 2,325,056 player additions, 2,325,047 removals/cash-outs, 1,454,006 sit-out changes, 1,000,000 rebuys, 1,000,000 top-ups, 159,041 automatic top-ups, 1,000,000 player swaps, and 1,000,000 player updates. Sampled action undo restored the exact gameplay signature and replayed to the same result 12,362 times.

The duplicate HU audit ran 100,000 paired deals and checked both hands for zero-sum plus rake, rake formula/cap, fold eligibility, showdown ranking and payout, identical hole cards/board across the duplicate pair, and swapped seat assignments. It recorded 33,652 showdowns, 166,348 fold wins, 1,445 tied showdowns, 65,696 rake-cap hits, and 100,000 pairing checks.

## Fixed-seed property and regression tests

`cargo test -p poketext-tables --release` also runs these stable invariant cases:

- A short all-in does not reopen a prior actor; cumulative short raises reopen action after reaching a full raise.
- A checked-to big blind can check or make the correct minimum raise; the action is not exposed as a new bet.
- A three-way tied pot keeps fractional chip shares, matching the Python reference behavior.
- Fold settlement preserves sub-micro pot chips without using the six-decimal display-rounded pot.
- Fixed seed `0xA2_659918`: 256 random legal-action hands, 2,342 checked actions, and 173 showdowns.
- Exact undo restores betting and chip state.
- Fixed seed `0xA2_CAFE`: 16 hands with player add/remove, sit-out, rebuy, top-up, swap, update, and automatic top-up accounting.
- Fixed seed `0x00D0_0DA2`: 512 duplicate HU deals / 1,024 audited hands with showdown, rake, zero-sum, and seat-pairing checks.
- A sub-nanostack blind remainder stays in the chip ledger after the seat is marked all-in.

## Bugs found and fixes

- Raise availability did not correctly account for incomplete all-in raises. The custom table and HU match runner now track the bet level each player last acted against: a short all-in does not reopen action, while cumulative short raises do once the full raise increment is met. Illegal direct raise requests are rejected without changing state.
- A matched big blind facing an existing wager could be offered a bet instead of a raise. Legal actions now distinguish a new bet from a raise, and the minimum raise target is the current bet plus the full raise increment.
- Undo restored chips and action history but could leave stale last-actor/stack-delta display state. These fields are now part of the undo snapshot; the fixed-seed restoration and replay checks compare the gameplay signature.
- Settlement used a six-decimal rounded pot for fold wins and rounded each winner's internal stack to four decimals. Fold settlement now uses raw contributions and dead money, while internal stacks retain full precision; API serialization still applies display rounding. The regression uses a `0.0000004` dead pot.
- Marking a seat all-in could discard a positive remainder at or below `1e-9` chips, and aggressive payment could exceed its available stack by floating-point residue. The table now retains those tiny remainders and caps actual aggressive contribution to the stack. A unit regression covers the sub-nanostack blind remainder; the million-hand campaign's aggregate residual was approximately `−1.2e−10` chips.
- Removing a seat now remaps acted-seat and last-action-bet tracking consistently with the remaining seat indices.
- The independent fold oracle initially used the UI-rounded pot to calculate expected rake. This produced a false residual in the first fuzz attempt; the oracle now computes from raw contributions, like the independent side-pot calculations. No further oracle failures occurred.

## Release throughput

Baseline and final measurements used the same command shape and five repetitions; the reported values are median hands/sec. Baseline command: `cargo run -p poketext-bench --bin bench_tables --release -- 2026 20000 5000 5`. Final command is recorded above.

| Scenario | Before | After | Change |
| --- | ---: | ---: | ---: |
| Custom 6-max random AI | 2,262.2 | 2,290.8 | +1.3% |
| Custom 6-max bots | 1,127.2 | 1,162.4 | +3.1% |
| Custom 9-max random AI | 1,389.5 | 1,584.5 | +14.0% |
| Duplicate HU, mc200 | 9,456.5 | 9,564.8 | +1.1% |
| Duplicate HU, mc0 | 43,553.8 | 47,239.1 | +8.5% |

No measured scenario regressed. Results are throughput measurements on the current machine and may vary between runs.

## Remaining issues

No open Track A2 invariant failures remain from these tests and campaigns. The Python reference rounds internal stacks to four decimals and uses simpler raise reopening behavior; this port deliberately keeps exact internal chip balances and implements no-limit incomplete-all-in reopening rules. Display serialization remains rounded, and tied pots retain fractional shares as in the Python reference.
