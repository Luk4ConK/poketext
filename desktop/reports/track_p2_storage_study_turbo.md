# Track P2: storage and study performance

Scope: `poketext-storage` and `poketext-study`. No schema, JSON key or public signature changed.

## Summary

| Goal | Result |
| --- | --- |
| Parser, 5,000 hands: 40,000–100,000+ hands/s | **150,000 hands/s** (11.3x), 81,000 hands/s on one thread (4.9x) |
| Disk import, 2,000 hands: 5x–25x | **Mixed.** SQLite ingest in batches of 40: 6.0x (10.6x in one batch). Full import, app wiring: 6.8x. Full import without an opponent model: **3.8x, below the goal** |
| `bench_modeler` no slower, ideally below 25–28 us | `profile` 30.9 -> 3.0 us on unchanged data, 27.9 -> 15.3 us when it must be computed |

What is left of the full import (about 1.5 ms per hand) is mostly the table simulator replaying the hand. It lives in `poketext-tables`, outside this track.

## Before and after

"Before" is commit `6a9e35d`, built with the same benchmark files. Times are the mean of the runs described under Method.

### Hand histories and disk

| Benchmark | Before | After | Speedup |
| --- | ---: | ---: | ---: |
| `split_hands`, 5,000 hands | 15.0 ms | 5.8 ms | 2.6x |
| `parse_hand` x 5,000, one thread | 303.9 ms (16,450/s) | 61.8 ms (81,000/s) | 4.9x |
| `parse_hand_histories`, 5,000 hands | 376.9 ms (13,270/s) | 33.3 ms (150,000/s) | 11.3x |
| `record_hand` loop, 2,000 hands, disk | 1,236.7 ms (1,620/s) | 832.3 ms (2,400/s) | 1.5x |
| `record_hands_batch`, 40 per batch, disk | 1,236.7 ms (loop) | 204.8 ms (9,770/s) | 6.0x |
| `record_hands_batch`, all 2,000 at once, disk | 1,236.7 ms (loop) | 116.6 ms (17,150/s) | 10.6x |
| Full import, 2,000 hands, 40 per request | 11,894.6 ms (168/s) | 3,135.4 ms (638/s) | 3.8x |
| Full import as wired in the app, 400 hands | 4,016.6 ms (100/s) | 593.9 ms (674/s) | 6.8x |
| Importing the same 2,000 hands again | 6,865.5 ms | 66.0 ms | 104x |

### Opponent model (`bench_modeler`, 1,500 hands, in memory)

| Benchmark | Before | After | Speedup |
| --- | ---: | ---: | ---: |
| `record_hand` | 52.0 us | 43.8 us | 1.2x |
| `profile` | 30.9 us | 3.0 us | 10.3x |
| `rnr_guidance` | 25.5 us | 0.62 us | 41x |
| `get_rnr_guidance` (JSON) | 27.9 us | 3.7 us | 7.6x |
| `get_profile` (JSON) | 122.0 us | 24.6 us | 5.0x |
| `profile`, 5% / 2 bb rake | 27.8 us | 2.5 us | 11.1x |
| `rnr_guidance`, 5% / 2 bb rake | 25.5 us | 0.54 us | 47x |
| `profile`, new modeler on every call | 27.9 us | 15.3 us | 1.8x |
| `record_hand` + `profile` | 62.9 us | 57.2 us | 1.1x |

The first seven rows after `record_hand` repeat a question about unchanged data, so the "after" times are **cache hits**. That is the normal case while a hand is being played or a roster is displayed. The last two rows show the cost when the cache cannot answer. Both versions print the same checksum (`sink=3294.0813`).

### Roster and study

| Benchmark | Before | After | Speedup |
| --- | ---: | ---: | ---: |
| `list_players` x 100 | 15.9 ms | 13.8 ms | 1.1x |
| `list_players` + 51 profiles, x 20 | 132.9 ms | 35.3 ms | 3.8x |
| Live table: 200 x (`record_hand` + 2 profiles) | 169.5 ms | 150.9 ms | 1.1x |
| `replay_to_decision` x 1,000 | 270.5 ms | 253.7 ms | 1.1x |
| `review_spot` x 1,000, disk | 453.4 ms | 402.6 ms | 1.1x |
| `study_summary` x 10 | 340.6 ms | 165.4 ms | 2.1x |
| `list_reviews(500)` x 10 | 541.1 ms | 362.6 ms | 1.5x |
| `list_study_reviews(500)` x 10 | 108.3 ms | 114.7 ms | 0.9x |
| Build payload + reconstruct actions, x 1,000 | 7.5 ms | 8.0 ms | no gain |
| `evaluate_decision` + `review_record`, x 1,000 | 30.6 ms | 32.1 ms | no gain |

The last three rows did not improve and measured about 5% slower, which is close to the variation between runs. The allocations removed from `compare` and `replay` therefore have no measurable effect. `replay_to_decision` is dominated by the simulator (about 250 of its 254 us).

## What changed

**Parser.** Hand-written scanners read the common line formats. A scanner either returns exactly the groups its regex would, or declines and the original regex runs. From 32 hands on, hands are parsed in parallel; hands and errors keep file order. Going from 8 to 16 threads does not help.

**Ingest.** `record_hand` and the new `PoketextDb::record_hands_batch` share one function for the recording rules. A batch reads each player's counters once, updates them in memory and writes them once, in one transaction. A batch is all or nothing, and hands that already exist are skipped. `record_tables_and_hands` does the same with table rows.

**Import.** The client sends the whole file with every request of 40 hands, and it used to be parsed again each time. The parsed export is now kept until the last chunk. Each chunk is written in one transaction. Imports that review hero decisions are not batched, because a review may read opponents recorded by earlier hands.

**Opponent model.** Player rows are cached per player, and computed profiles per modeler. A write drops the affected players. Writes by another process are detected with `PRAGMA data_version`.

**Study.** `study_summary` scans the journal once instead of once per section.

## Behaviour to know about

- **A crash during an import** can lose the current chunk (at most 50 hands, the server limit) instead of only the current hand. Importing the file again adds the missing hands. If a batch transaction fails without a crash, its records are written one by one as before.
- **Memory:** an import abandoned halfway keeps its parsed export until the next import finishes or the service is dropped.
- **WAL size:** `wal_autocheckpoint` is 4,000 pages instead of 1,000, so the `-wal` file can reach about 16 MB. `synchronous=NORMAL` is unchanged.
- **`Cargo.lock`:** `poketext-study` now lists `rayon` and `memchr`. Both were already in the lock file, so no package or version was added.

## Tried and dropped

| Setting | `record_hand` loop | Batches of 40 |
| --- | ---: | ---: |
| Defaults | 1,100 ms | 213 ms |
| `wal_autocheckpoint=4000` (**kept**) | 849 ms | 203 ms |
| plus 16 MB page cache | 832 ms | 205 ms |
| plus `temp_store` and `mmap_size` | 836 ms | 202 ms |
| `mmap_size` alone | 1,262 ms | 246 ms |

These are single exploratory measurements, useful only to compare the settings with each other.

## Evidence that results are unchanged

Old and new code were run side by side in a scratch project that is not part of the commit. No difference was found in:

| Area | Compared |
| --- | --- |
| Parser | 96,000 altered hands (about half valid) and 96,000 random strings |
| Storage | 16 random histories: all rows, profiles and about 15,000 guidance results |
| Study | 32,000 random cases each of `compare_with_strategy`, `classify_hero_action` and `reconstruct_street_actions` |
| Journal | `study_summary` and `list_study_reviews` over 8 random journals, including NULL and empty data |

Creation timestamps were excluded, since they differ between any two runs.

New permanent tests:

- `record_hands_batch_writes_exactly_the_rows_of_record_hand`
- `record_hands_batch_rolls_back_completely_on_error`
- `batch_keeps_sql_semantics_for_non_numeric_counters`
- `cached_profiles_never_go_stale`
- `scanners_agree_with_the_regexes_on_altered_hands`
- `normalize_card_accepts_exactly_the_documented_tokens`
- `parallel_parsing_keeps_hands_and_errors_in_file_order`
- `batched_import_equals_hand_by_hand_import`

## Verification

| Command | Result |
| --- | --- |
| `cargo test -p poketext-storage -p poketext-study --release` | 104 passed, 0 failed (includes `matches_python_modeler_output` and `opens_existing_python_database_copy`) |
| `cargo clippy -p poketext-storage -p poketext-study --all-targets -- -D warnings` | 0 warnings |
| `cargo check -p poketext-desktop -p poketext-bench` | passes |

## Method

Ryzen 7 5700U (8 cores, 16 threads), Windows 11, on mains power, release profile.

- Old and new binaries ran alternately: `bench_ingest` old, new, new, old; `bench_modeler` three times each.
- A run was to be discarded if a compiler was active at the same time. None had to be.
- Each `bench_ingest` run reports the median of 7 repetitions (3 for full imports). The tables average those medians. `bench_modeler` reports means over 5,000 calls.
- An earlier baseline taken while other builds were running was up to twice as slow. It is not used here, because it would have overstated the gains.
- The spread between runs was mostly under 10%. The exception is the old `parse_hand_histories` (337 and 417 ms); against its faster run the speedup is 10.1x.
- "Disk" is a temporary directory on the system drive. The import benchmarks use a stub decider, so no solver time is included.

```powershell
cargo run -p poketext-storage --example bench_modeler --release
cargo run -p poketext-study --example bench_ingest --release
cargo run -p poketext-study --example bench_ingest --release -- "disk record"   # only matching rows
```
