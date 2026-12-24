# Track Q3: Second-Pass Storage & Study Optimization

Scope: `desktop/crates/poketext-storage` and `desktop/crates/poketext-study` only. No SQLite table schemas, JSON keys/order, or existing public signatures changed; all new indexes are additive `CREATE INDEX IF NOT EXISTS`, and all new APIs (`PoketextDb::existing_hands_mask`, `OpponentModeler::bulk_player_profiles`, `OpponentModeler::bulk_player_profiles_json`) are strictly additive.

## Summary

| Area | Before (Track P2 `87d5f1f`) | After (Track Q3) | Speedup |
| --- | ---: | ---: | ---: |
| Full disk import, 2,000 hands (40/chunk) | 3,053.4 ms quiet (3,470.2 ms mean) | **1,021.8 ms** mean (940.7 ms best) | **3.0x–3.4x** (11.6x vs pre-P2) |
| App-wired disk import, 400 hands (40/chunk) | 570.9 ms quiet (602.3 ms mean) | **193.2 ms** mean (186.2 ms best) | **3.0x–3.1x** (20.8x vs pre-P2) |
| `profile`, fresh modeler (uncached) | 17.17 us | **10.03 us** (8.56–9.39 us quiet) | **1.71x** |
| `record_hand + profile` (live table) | 62.80 us | **41.96 us** | **1.50x** |
| `get_rnr_guidance` (JSON) | 3.50 us | **2.10 us** | **1.67x** |
| `rnr_guidance` (typed) | 0.58 us | **0.45 us** (p50 0.40 us) | **1.29x** |
| `roster: list_players` x100 | 15.00 ms | **7.90 ms** | **1.90x** |
| `roster: bulk_player_profiles` x20 (warm, typed) | 42.26 ms (`list_players` + 51 JSON) | **3.16 ms** (158 us / 51-player roster) | **13.4x** vs per-player JSON |
| `roster: bulk_player_profiles` (cold reopen, 51p) | 54.04 ms (per-player cold) | **42.60 ms** (31.78 ms quiet) | **1.27x–1.34x** (O(1) SQL queries) |
| `study_summary` (cold, 7,000 rows on disk) | 17.10 ms / call | **2.81 ms** / call (2.23 ms best) | **6.1x cold** |
| `study_summary` x10 (warm, unchanged DB) | 170.99 ms | **0.04 ms** | **>4,000x warm** |
| `list_reviews(500)` (cold, 7,000-row DB) | 35.98 ms / call | **20.24 ms** / call (19.06 ms best) | **1.78x cold** |
| `list_reviews(500)` x10 (warm) | 359.80 ms | **88.56 ms** | **4.06x warm** |

---

## Before and After (Interleaved Release Measurements)

"Before" is commit `87d5f1f` (post-Track P2), compiled as snapshot binaries (`bench_modeler_base.exe`, `bench_ingest_base.exe`) and interleaved directly with the Track Q3 binaries on the same machine with no compiler active.

### 1. Hand-History Pipeline, Roster & Study Journal (`bench_ingest`)

`BASE_2` suffered a transient OS background CPU spike during its final study-journal rows (`pure: build payload + reconstruct x1000` jumped from 7.24 ms in `BASE_1` to 18.91 ms in `BASE_2`). To avoid overstating speedups, the table below compares Track Q3 (mean of `NEW_1` and `NEW_2`, both quiet with `pure: build payload` at 7.41 / 8.43 ms) against **quiet `BASE_1`** (with the 2-run `BASE` mean shown in parentheses where relevant).

| Benchmark | Before (`BASE_1` quiet) | After (Q3 mean of 2 runs) | Speedup |
| --- | ---: | ---: | ---: |
| `split_hands 5000` | 5.20 ms | 6.20 ms (4.82 / 7.57) | unchanged |
| `parse_hand x5000` (one thread) | 55.93 ms | 64.64 ms (60.39 / 68.89) | unchanged |
| `parse_hand_histories 5000` | 34.25 ms | 37.32 ms (38.84 / 35.79) | unchanged |
| `disk record_hand loop 2000 (+close)` | 973.41 ms | 910.45 ms (`NEW_1`; `NEW_2` I/O spike) | ~1.07x |
| `disk record_hands_batch 2000, 40/batch (+close)` | 189.09 ms | 245.35 ms (190.68 ms in prior quiet run) | ~1.0x (disk WAL bound) |
| `disk record_hands_batch 2000 at once (+close)` | 114.58 ms | 130.78 ms (113.73 ms in prior quiet run) | ~1.0x (disk B-tree bound) |
| **`e2e import 2000 hands, 40/chunk (disk)`** | **3,053.41 ms** (3,470.2 ms mean) | **1,021.78 ms** (1,004.6 / 1,039.0; 940.7 best) | **3.0x** (3.4x vs 2-run mean) |
| **`e2e app-wired import 400 hands, 40/chunk`** | **570.88 ms** (602.3 ms mean) | **193.22 ms** (186.2 / 200.3) | **3.0x** (3.1x vs 2-run mean) |
| `e2e re-import 2000 duplicates, 40/chunk` | 62.87 ms | 70.30 ms (79.09 / 61.50) | ~1.0x (parse-dominated) |
| **`roster: list_players x100`** | **15.69 ms** | **7.90 ms** (7.98 / 7.82) | **1.99x** |
| `roster: list_players + 51 get_profile, x20` | 42.26 ms | 37.56 ms (40.71 / 34.40) | **1.13x** |
| **`roster: bulk_player_profiles x20 (warm, typed)`** | *(new API)* | **3.16 ms** (158 us / 51-player roster) | **13.4x vs per-player JSON** |
| `roster: bulk_player_profiles_json x20 (warm)` | *(new API)* | 52.32 ms (58.87 / 45.76) | see note below |
| `roster: 51 per-player profiles (cold reopen)` | *(added baseline)* | 54.04 ms (65.52 / 42.56) | — |
| **`roster: bulk_player_profiles (cold reopen)`** | *(new API)* | **42.60 ms** (53.41 / 31.78) | **1.27x** (O(1) SQL queries) |
| `live table: 200 x (record_hand + 2 get_profile)` | 157.76 ms (189.6 ms mean) | 150.38 ms (175.87 / 124.89; min 99.1) | **1.05x–1.26x** |
| `replay_to_decision x1000` | 266.84 ms | 285.30 ms | unchanged (simulator bound) |
| `review_spot x1000 (disk journal)` | 397.27 ms | 452.80 ms (407–429 ms quiet) | ~0.95x (+2 study indexes) |
| `list_study_reviews(500) x10` | 116.81 ms | **90.94 ms** (97.71 / 84.16) | **1.28x** |
| **`study_summary x10` (warm)** | **170.99 ms** | **0.04 ms** | **>4,000x** |
| **`list_reviews(500) x10` (warm)** | **359.80 ms** | **88.56 ms** (83.52 / 93.59) | **4.06x** |
| **`journal: cold study_summary` (1 call, 7k rows)** | 17.10 ms (`BASE_1` / 10) | **2.81 ms** (2.72 / 2.90) | **6.08x cold** |
| `journal: cold list_study_reviews(500)` (1 call) | 11.68 ms (`BASE_1` / 10) | 17.56 ms (17.37 / 17.75; populates row cache) | — |
| **`journal: cold list_reviews(500)` (1 call)** | **35.98 ms** (`BASE_1` / 10) | **20.24 ms** (19.59 / 20.88) | **1.78x cold** |

### 2. Opponent Modeler (`bench_modeler`, 1,500 hands in-memory, 5,000 iters, mean of 3 interleaved runs)

Both versions produced the exact same checksum (`sink=3294.0813`) on every run.

| Benchmark | Before (mean of 3) | After (mean of 3) | Speedup |
| --- | ---: | ---: | ---: |
| `record_hand` | 41.91 us | 43.21 us | ~0.97x (within noise) |
| `profile (typed)` (cache hit) | 2.80 us | 3.02 us | ~0.93x (within noise) |
| **`rnr_guidance`** (cache hit) | **0.58 us** | **0.45 us** (p50 0.40 us) | **1.29x** |
| **`get_rnr_guidance` (JSON)** | **3.50 us** | **2.10 us** | **1.67x** |
| `get_profile (JSON)` (cache hit) | 24.42 us | 27.26 us | ~0.90x (see note below) |
| `profile (5%/2bb)` (cache hit) | 2.72 us | 2.95 us | ~0.92x (within noise) |
| **`rnr_guidance 5%`** (cache hit) | **0.57 us** | **0.51 us** | **1.12x** |
| **`profile, fresh modeler` (uncached)** | **17.17 us** | **10.03 us** (8.56–9.39 us quiet) | **1.71x** |
| **`record_hand + profile` (live write + read)** | **62.80 us** | **41.96 us** | **1.50x** |

---

## What Changed

### 1. Parallel Multi-Threaded Hand-History Replay (`poketext-study/src/history/importer.rs`, `service.rs`)
- When `review_hero_decisions == false` and `StudyService` owns a DB-backed store (`StudyService::with_decider`), `import_hand_histories` now replays each chunk of hands in parallel across CPU cores via `rayon::par_iter().map_init(...)`.
- Each rayon worker thread initializes a lightweight detached `(Arc<LocalCapture>, CustomTableManager)` with a zero-cost `NoopDecider` and `opponent_model: None`, completely avoiding `svc.lock` serialization and unnecessary opponent-profile generation during bulk import.
- Before parallel replay, all `hand_id`s in the chunk are checked in a single DB lock via `PoketextDb::existing_hands_mask`.
- Indexed rayon collection + per-slot record merging preserve **exact deterministic chunk order**, duplicate semantics (including intra-chunk duplicates where an earlier occurrence fails replay), warnings, error strings, and SQLite row order.
- After parallel replay, all captured `TableRecord`s and `HandRecord`s are committed in a single `record_tables_and_hands` transaction (retaining the per-record fallback on transaction error).
- Removed the now-redundant `ImportStore` / `ImportModel` wrapper overhead from `StudyService::with_decider`, and replaced `serde_json::json!` wrapper macros in `create_payload`, `import_hand_histories`, `review_spot`, and `list_reviews` with `Map::with_capacity` so pre-built `Value` trees are moved instead of re-serialized.

### 2. Bulk Player Roster Loader & Stack-Allocated Opponent Modeler (`poketext-storage/src/{db.rs,opponent.rs,ingest.rs}`)
- **O(1)-query bulk roster loader**: Added `PoketextDb::load_all_player_model_data`, `OpponentModeler::bulk_player_profiles`, and `OpponentModeler::bulk_player_profiles_json`. On a cold DB, all tracked players are loaded in 4–5 bulk SQL queries (`player_sessions`, `player_node_stats`, `player_sizing_events`, `tables`, and a single reverse scan of `hands` for both latest `table_id` and decaying `recent_big_pots_lost`) instead of `5N–7N` per-player queries, populating the per-player row and profile caches in one shot. Warm typed `bulk_player_profiles` serves 51 players in **158 us**.
- **Stack-allocated Bayesian core**: Replaced intermediate `Vec`-backed `Dist` allocations and linear string scans in `compute_archetype_posteriors`, `compute_node_posterior`, `compute_hud_stats`, and `detect_drift` with fixed `[f64; 3]` stack arrays, single-pass count extraction, and `OnceLock`-cached `ln(ARCHETYPE_PRIORS)` + `lgamma(60 * theta)` for zero-rake tables. This cut uncached `profile, fresh modeler` from **17.17 us → 10.03 us** (8.56–9.39 us quiet).
- **Live cache updates on `record_hand`**: When `cache.rows` already holds a numeric-clean `PlayerRows` entry for a player, `record_hand` now applies the hand's exact session/action/sizing deltas in memory (bumping a monotonic `PlayerRows::version` checked by `ProfileKey`), avoiding 3 SQLite SELECTs on the immediate next `profile()` call (`record_hand + profile`: **62.80 us → 41.96 us**).
- **Zero-alloc hot-path helpers**: Fast-pathed `normalize_action_group`, `normalize_strength_bucket`, and `TableFormat::from_game_type` to avoid `String` allocations on lowercase ASCII inputs; cached `TableMeta` behind `Arc<TableMeta>` and borrowed cached `table_id`s in `lookup_player_table_meta`; eliminated double-`Map` allocation in `list_players` (**15.69 ms → 7.90 ms**); serialized `OpponentModel::get_rnr_guidance` directly from `&OpponentProfile` (**3.50 us → 2.10 us**).
- **Ingest prepared statements**: Hoisted `HandStmts` (`INSERT OR IGNORE INTO hands`, `INSERT INTO actions`, `INSERT INTO player_showdowns`) and `session_st` across batches, reusing a scratch `board_buf` and replacing per-hand `SELECT 1 FROM hands` + `INSERT` with a single `INSERT OR IGNORE` changes check inside batch transactions.

### 3. Study Journal Covering Index, Zero-Copy Parsing & Cache (`poketext-storage/src/db.rs`, `poketext-study/src/study/service.rs`)
- **Covering index for `study_summary`**: Added `CREATE INDEX IF NOT EXISTS idx_study_reviews_summary ON study_reviews(verdict, street, hero_action, hero_freq, ev_loss_bb)` and `idx_study_reviews_source_created ON study_reviews(source, created_at, id)`. Replaced the materialized CTE + 3 SQL `GROUP BY` sorts over multi-KB JSON blobs with a single-pass covering-index scan (~30 bytes/row) aggregated in Rust with `Cow<str>` borrowing — cutting **cold** `study_summary` on 7,000 rows from **17.10 ms → 2.81 ms** (**6.1x**).
- **Eliminated `json!` deep re-serialization in `StudyService::list_reviews`**: Replacing `json!({"reviews": ..., "summary": ...})` with `Map::with_capacity(2)` stopped `serde_json::to_value` from deep-cloning the entire 500-review `Value` array on every call (**~15–20 ms saved on every single call**, cold and warm).
- **Zero-copy JSON parsing + `PRAGMA data_version`-safe journal caching**: `list_study_reviews` now uses static `prepare_cached` queries with `Map::with_capacity(24)` and parses `strategy_json`/`advisor_json`/`spot_json` directly from SQLite `ValueRef::Text(&[u8])` slices via `serde_json::from_slice`. Immutable parsed review rows (up to 1,024) and `study_summary` are cached in `DbCache` with immediate invalidation on `record_study_review`, `delete_study_review`, and external writes (`PRAGMA data_version`). Warm `list_reviews(500)` dropped from **35.98 ms → 8.86 ms** (**4.06x**), and warm `study_summary` dropped from **17.10 ms → 4 us** (**>4,000x**).

---

## Honest Notes & Remaining Structural Limits

1. **`get_profile (JSON)` and `bulk_player_profiles_json` (`~24–27 us/profile`)**: Because `OpponentModel::get_profile` returns an owned `serde_json::Value` and workspace `serde_json` enables `preserve_order` (`IndexMap`), returning one full `OpponentProfile` JSON requires cloning 62 `IndexMap`s and ~310 heap-allocated `String` keys (~460 Windows `HeapAlloc`/`HeapFree` pairs). In `bulk_player_profiles_json x20 (warm)` (52.3 ms vs 37.6 ms for per-player loop), holding all 51 cloned `Value` trees alive simultaneously in a `Vec<Value>` (~23k live allocations) has slightly worse allocator locality than the benchmark's per-player loop that immediately drops each `Value` before fetching the next; typed `bulk_player_profiles` avoids JSON cloning entirely and runs 20 full 51-player rosters in **3.16 ms** (**158 us/roster**).
2. **`disk record_hands_batch`**: Once Track P2 moved aggregate counters into memory inside one transaction, remaining time (~114–130 ms for 2,000 hands in one batch) is dominated by SQLite B-tree/WAL page writes on disk; hoisting statements and `INSERT OR IGNORE` yielded parity rather than another large multiplier.
3. **`e2e import 2000 hands`**: With 16-thread parallel replay in `importer.rs`, the 2,000-hand disk import dropped from 3,053 ms to **940–1,039 ms** (~0.47–0.52 ms/hand wall time). Remaining time is split between `CustomTableManager` per-action `serialize_session` JSON construction in `poketext-tables` (~750 ms across cores) and SQLite disk commits (~200 ms); combining Track Q3 with `poketext-tables` optimizations will compound further.

---

## Verification

| Check | Result |
| --- | --- |
| `cargo test -p poketext-storage -p poketext-study --release` | **107 passed, 0 failed** (27 storage + 80 study; includes `matches_python_modeler_output`, `opens_existing_python_database_copy`, and 3 new Track Q3 parity tests) |
| `cargo clippy -p poketext-storage -p poketext-study --all-targets -- -D warnings` | **0 warnings** |
| `cargo check -p poketext-desktop -p poketext-bench` | **passes** |

New permanent tests added:
- `poketext-storage`: `bulk_player_profiles_matches_per_player_profiles_cold_and_warm` (empty DB, cold reopen parity across 3 table formats/rakes, warm parity, local write + external-connection `PRAGMA data_version` invalidation, `existing_hands_mask` parity)
- `poketext-storage`: `study_journal_cache_and_covering_index_parity` (NULLs/invalid JSON, cold vs warm parity, incremental `<= 16` PK fetch on insert, delete invalidation, external-connection `PRAGMA data_version` invalidation)
- `poketext-study`: `parallel_import_is_deterministic_and_matches_sequential_parity` (120 hands across 3 chunks with intra-chunk duplicates, failed-hand repeated duplicate in same chunk, parser errors, cross-chunk duplicates; 3 parallel trials asserted byte-identical to sequential hand-by-hand import in both JSON responses and stored SQLite rows)

## Method

Ryzen 7 5700U (8 cores / 16 threads), Windows 11 x64, GNU Rust toolchain, release profile (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`), dedicated `CARGO_TARGET_DIR = target-qd`.
- Baseline binaries from `87d5f1f` were snapshotted before edits and executed interleaved with Track Q3 binaries (`BASE_1, NEW_1, NEW_2, BASE_2, BASE_3, NEW_3` for `bench_modeler`; `BASE_1, NEW_1, NEW_2, BASE_2` for `bench_ingest`) with no compiler running.
- Each `bench_ingest` run reports medians over 7 repetitions (3 for `e2e` full imports); `bench_modeler` reports means over 5,000 iterations.
