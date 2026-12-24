# Track Q4: desktop app performance

Speed-up of the Arena, Solver Lab, simulator, player and journal tabs, and the folder review after a session. Baseline is `87d5f1f`. Only `desktop/app/**` and this report changed.

## Result

- **Arena A/B runs 1.6-1.8x faster**, with identical results.
- **Folder review runs 3 captures at a time**: a simulated batch of 12 went from 2.7 s to 1.0 s.
- **`GET /v1/players` is about 3x faster** with 61 players.
- **The Solver Lab goal of 1.7-2x is not met.** The GTO comparison gains about 1.3-1.4x on the flop and 1.4-1.6x on the turn, part of which is noise. The river is unchanged on purpose.
- Tests (44/44), clippy (0 warnings) and `node --check` pass.

Three points differ from the brief:

1. The parallel jobs use `std::thread::scope`, not `rayon::join`, because it was faster ([why](#why-not-rayonjoin)).
2. The deals inside arm A are still played one after another. They cannot be split without changing the results ([why](#why-arm-a-is-not-split-by-deal)).
3. `main.rs` already did most of what the brief asked for, so little changed there.

## Before and after: native routes

Host: Ryzen 7 5700U (8 cores / 16 threads). The old and new binaries ran alternately, three rounds, each pass starting only after three load samples in a row below 25 %. Every pass takes the median of 3 repetitions (arena), 24 (solver), 12 (`/v1/players` cold) or 120 (other GETs). The table shows the median of the three passes, and the best single repetition.

Load still rose above 25 % during some passes, up to 66 %. Rows marked *control* run code this change did not touch, so their movement shows the noise: 0.98-1.08x in the arena, 1.04-1.22x in the solver.

| Arena | Before | After | Speed-up | Best before → after |
|---|--:|--:|--:|--:|
| A/B, calling_station, 40 deals | 1279 ms | **744 ms** | 1.72x | 1141 → 665 |
| A/B, calling_station, 80 deals | 2422 ms | **1513 ms** | 1.60x | 2344 → 1371 |
| A/B, tag, 40 deals | 752 ms | **461 ms** | 1.63x | 729 → 425 |
| A/B, tag, 80 deals | 1588 ms | **890 ms** | 1.78x | 1359 → 837 |
| A/B, lag, 80 deals | 1732 ms | **1091 ms** | 1.59x | 1636 → 1032 |
| *control:* A only, calling_station, 40 | 588 ms | 545 ms | 1.08x | 524 → 507 |
| *control:* A only, calling_station, 80 | 1171 ms | 1201 ms | 0.98x | 1145 → 1123 |
| *control:* A only, tag, 40 | 351 ms | 338 ms | 1.04x | 308 → 316 |
| *control:* A only, tag, 80 | 695 ms | 699 ms | 0.99x | 660 → 663 |
| *control:* A only, lag, 80 | 891 ms | 882 ms | 1.01x | 787 → 839 |

"Preset" is the spot the UI offers. "Wide" uses broad ranges on both sides at 1000 iterations, the UI's cap.

| Solver Lab, `rnr_p = 0.5` | Before | After | Speed-up | Best before → after |
|---|--:|--:|--:|--:|
| Flop preset, with GTO comparison | 4.99 ms | **3.81 ms** | 1.31x | 4.17 → 3.40 |
| Flop wide, with GTO comparison | 11.83 ms | **8.61 ms** | 1.37x | 9.58 → 6.89 |
| Turn preset, with GTO comparison | 13.20 ms | **8.19 ms** | 1.61x | 10.05 → 7.59 |
| Turn wide, with GTO comparison | 18.11 ms | **12.88 ms** | 1.41x | 12.23 → 11.09 |
| River preset, with GTO comparison (still sequential) | 1.15 ms | 0.95 ms | noise | 0.83 → 0.86 |
| River wide, with GTO comparison (still sequential) | 2.89 ms | 2.32 ms | noise | 2.25 → 2.13 |
| *control:* flop preset, no comparison | 2.99 ms | 2.61 ms | 1.15x | 2.41 → 2.02 |
| *control:* flop wide, no comparison | 6.40 ms | 5.98 ms | 1.07x | 4.81 → 4.78 |
| *control:* turn preset, no comparison | 6.05 ms | 5.46 ms | 1.11x | 5.08 → 4.60 |
| *control:* turn wide, no comparison | 5.30 ms | 5.08 ms | 1.04x | 3.88 → 4.26 |
| *control:* river preset, no comparison | 0.67 ms | 0.57 ms | 1.18x | 0.47 → 0.51 |
| *control:* river wide, no comparison | 1.57 ms | 1.28 ms | 1.22x | 1.15 → 1.13 |

| Read-only routes | Before | After | Speed-up | Best before → after |
|---|--:|--:|--:|--:|
| `/v1/players`, 61 players, first request after opening the database | 11.60 ms | **3.56 ms** | 3.3x | 11.05 → 3.28 |
| `/v1/players`, 61 players, repeated | 2.98 ms | **1.02 ms** | 2.9x | 2.69 → 0.97 |
| `/v1/health`, repeated within 30 s | 17.0 ms | **0.003 ms** | cached | 15.9 → 0.003 |
| `/v1/vision/status`, repeated within 30 s | 17.3 ms | **0.001 ms** | cached | 15.8 → 0.001 |
| `/v1/pool` | 0.237 ms | 0.234 ms | same | 0.222 → 0.220 |
| `/v1/benchmarks` | 0.012 ms | 0.010 ms | same | 0.010 → 0.009 |
| `/v1/metrics` | 0.002 ms | 0.002 ms | same | 0.002 → 0.002 |

The first `/v1/health` or `/v1/vision/status` request in any 30 s still costs the full 16-17 ms.

**Same results.** The benchmark writes every response without its timing fields. Arena and solver files are byte-identical between the two builds in all three rounds. The GET files are identical except for 25 random `hh_…` import ids, which also change between two runs of the same build.

## Before and after: UI

Old and new `app.js` ran in headless Edge against recorded responses, alternately, three times each. Times are the median of the three runs and include style and layout. Element counts are exact and are the better evidence: the same unchanged function measured anywhere from 5 to 17 ms across runs on this laptop.

| Action | Before | After | DOM elements created |
|---|--:|--:|--:|
| Folder batch: 12 files, 11 analyses of 150-250 ms (simulated) | 2720 ms | **1002 ms** | 264 → 22 thumbnails |
| Custom table, one live step | 5.1 ms | **2.8 ms** | 411 → 115 |
| Reload the player roster (61 players) | 35.3 ms | 27.5 ms | 1862 → 1313 |
| Select a player among 500 | 73.2 ms | **17.0 ms** | 4872 → 372 |
| Render the journal (200 rows) | 72.3 ms | 66.1 ms (within noise) | 10900 → 4300 |
| Solver 13x13 grid (code unchanged) | about 5-17 ms | about 5-17 ms | 603 → 603 |

- Opening the Custom tab for the first time makes 6 requests instead of 7.
- Returning to an unchanged journal makes no request; before it made 1.
- 83 DOM snapshots of the changed views matched between the old and new `app.js`. The comparison ignored whitespace and the new `decoding="async"` image attribute.

The batch times use a simulated vision service. The real gain depends on the vision backend, and a rate-limited one may not reach 3x.

## What changed

### `heavy.rs`

- Arena arms A and B run at the same time when A/B is on. Each arm has its own router, random streams and opponent. Only arm B uses the opponent model and saves hands.
- The RNR and GTO solves run at the same time on the flop and turn. On the river a solve takes about 1 ms, and a second thread made it slower (0.9-1.1 → 1.6 ms), so it stays sequential.
- One needless copy of arm A's summary is gone. The grid and JSON assembly had no other cost worth removing.

### `api.rs`

- `/v1/players` builds its rows from the typed profile instead of building the full profile JSON and discarding most of it. It was not made parallel: the database is a single locked connection.
- The vision backend status is kept for 30 s. Each lookup searched `PATH` for the Claude program, and the UI requests `/v1/health` after every table action. The lookup still happens only when a request asks for it; there is no timer.
- Long requests no longer hold the services lock. Before, switching databases during an Arena run waited for it to finish, and every other request waited behind the switch.

### `main.rs`

Already in place before this track: heavy routes ran off the UI thread, the UI files were compiled into the binary, and JSON was encoded with `serde_json::to_vec`. Changed:

- Request bodies and UI files are no longer copied.
- UI files are sent with `no-cache`, so an update never shows an old page, and API replies with `no-store`.

### `app.js`

- Folder analysis reads and analyzes at most 3 captures at once, with live progress such as `Analizando 5/11… (3 terminadas)`. The queue keeps the folder order whichever file finishes first. It starts only from the two existing buttons, and a second click during a batch does nothing.
- Only the status label of a capture is updated, not the whole thumbnail list.
- The custom table replaces only the seats, board cards, events and history rows that changed.
- Hidden tabs are no longer redrawn on header refreshes, and journal details are built when a row is opened.
- If two players are clicked quickly, a late reply for the first no longer replaces the second.

## Decisions

### Why not `rayon::join`

The turn solver uses its own team of threads, but drops to one thread when it is called from inside a Rayon worker (`river_team_size` in `turn_two_street.rs`). `rayon::join` puts both jobs in that situation; plain threads do not. All three variants gave identical results:

| Prototype, median | Sequential | `rayon::join` | Threads |
|---|--:|--:|--:|
| Arena A/B, calling_station, 40 deals | 1139 ms | 859 ms | **697 ms** |
| Arena A/B, calling_station, 80 deals | 2358 ms | 1826 ms | **1480 ms** |
| Arena A/B, tag, 80 deals | 1467 ms | 1011 ms | **850 ms** |
| Solver, turn wide | 15.3 ms | 19.4-20.2 ms | **13.2 ms** |
| Solver, flop preset | 5.0 ms | **3.6-3.9 ms** | 4.0 ms |

### Why arm A is not split by deal

The brief assumed arm A keeps no state between deals. It does:

- The router, the opponent and the evaluation each draw from one random stream that runs across all hands, and the number of draws depends on how each hand went.
- The flop cache groups similar spots, so a cached answer depends on which hand reached it first.
- The `tilt_drift` opponent changes with the number of hands it has seen.

Splitting the deals would change the results for a given seed. Seeding each deal separately would allow it, but it would change every past benchmark number and needs work in `desktop/crates/**`.

## Behaviour to know about

- **Arena latency reads a little higher in A/B mode**, because the arms now share the processor. Over 80 deals, arm A's p95 went from 6.3 to 7.9 ms (calling_station) and from 6.0 to 7.7 ms (tag). Its p50 barely moved (1.26 → 1.18 and 1.11 → 1.10 ms). A/B latencies should not be compared with those of older runs.
- **Solves have a 250 ms time limit.** Turn decisions take about 10 ms, so running two arms leaves wide margin, and results matched even with the host at 100 % load. A far slower machine could in principle reach the limit sooner than before.
- **If arm A fails, arm B's hands may already be saved.** Before, arm B never started. An unknown opponent is still rejected before any hand is played.
- **Installing or removing the Claude program can take up to 30 s to show** in the status.
- **A folder batch can run 3 vision calls at once**, so it uses more memory and reaches a rate limit sooner.

## Policy checks

- `quick_session.rs` and the `Captura -> RTA` path are untouched.
- No watcher, polling or timer was added.
- `e2e_ui_has_no_automatic_folder_analysis`, `e2e_updates_run_only_on_explicit_clicks` and `e2e_ui_contract_every_frontend_route_is_wired` are unmodified and pass.

## New tests

- `parallel_arena_arms_equal_sequential_arms`: three opponents, including `tilt_drift`; also compares the learned profile.
- `gto_comparison_equals_two_separate_solves`: flop, turn and river.
- `a_panic_in_the_second_job_reaches_the_caller`
- `static_files_come_from_memory_with_type_and_cache_headers`
- `e2e_long_request_does_not_block_database_switch_or_other_requests`
- `e2e_player_roster_rows_match_the_full_profiles`
- `e2e_ui_batch_analysis_is_bounded_and_runs_only_from_the_two_buttons`: a check of the source text; the running behaviour was checked in Edge.

## Reproduce

```powershell
node --check desktop/app/ui/app.js
cd desktop
cargo test -p poketext-desktop --release
cargo clippy -p poketext-desktop --all-targets -- -D warnings
cargo run -p poketext-desktop --release --example app_bench -- out.json 3          # everything
cargo run -p poketext-desktop --release --example app_bench -- out.json 3 arena    # one group
```

For a "before" build, copy `app/examples/app_bench.rs` into a checkout of `87d5f1f`. The Edge comparison script is not in the repository. The packaged app itself was not launched; the native side was exercised through the same route function `main.rs` calls.
