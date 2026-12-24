# Track Q1: `poketext-tables` Performance Optimization Report

**Crate:** `desktop/crates/poketext-tables`  
**Branch:** `t3/tables-turbo-perf`  
**Host / Toolchain:** Windows 11 x64, Rust GNU toolchain (`--release`, `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`)

---

## Executive Summary

Profiling `poketext-tables` revealed six major bottlenecks across custom 2–9 player tables (`custom_table.rs`), the HU duplicate match arena & AIVAT estimator (`match_runner.rs`, `stats.rs`), built-in heuristic bots (`baselines.rs`), and shared utilities (`util.rs`):

1. **`py_round` decimal format+parse overhead (`util.rs`):** Every call allocated a `String`, formatted with decimal serialization, and re-parsed via `str::parse::<f64>()`. Called dozens of times per action and ~75+ times per snapshot.
2. **Redundant `GameState` & `serde_json::Value` churn (`custom_table.rs`):** `apply_action`, `execute_action`, and `serialize_session` each constructed throwaway `GameState` structs (cloning seats, strings, and growing action histories); `advance_turns` rebuilt a full `GameState` on every bot/AI decision; `execute_action` eagerly allocated `serde_json::Map`s for `action_logs`, `event_feed`, and `last_ai_telemetry`; `position_labels` allocated a `Vec<String>` on every call; `betting_round_complete` allocated two `Vec`s per action.
3. **$O(N^2)$ undo snapshots (`custom_table.rs`):** `make_undo_snapshot` deep-cloned `actions`, `action_logs` (`Vec<Value>`), `seats` (all `String`s), `BTreeSet`, and `HashMap`s on every `apply_action` call during `StudyService::replay_to_decision` and bulk hand-history imports.
4. **Slow card/hand evaluation & MC allocation churn (`match_runner.rs`, `baselines.rs`):** `eval7` heap-allocated a `Vec<Card>` on every MC rollout (up to 1,600+ allocs/hand); `exact_or_mc_hu_equity` and `HeuristicBaseline::act` copied decks into heap `Vec`s and ran ChaCha12 `StdRng` per card draw.
5. **Unconditional HU DB logging & per-action `GameState` rebuilds (`match_runner.rs`):** `play_single_hu_hand` built `action_logs` (`serde_json::Value` maps), `node_key`, and `eff_spr` even when `db.is_none()`, and allocated a brand new `GameState` on every betting action.
6. **`serde_json::Map` (`IndexMap`) rehashing (`custom_table.rs`, `stats.rs`):** `json!({ ... })` built 0-capacity `IndexMap`s that rehashed repeatedly for 38-key sessions, 28-key seats, 11-key events, and 9-key action logs; `summarize_match` allocated a `Vec` per deal.

Eliminating these bottlenecks delivered **2.65× to 7.84×** interleaved median speedups across all nine benchmark scenarios while maintaining **100% API, JSON schema, rounding, undo, and poker-rules invariant parity** (verified via 32/32 release tests, 0 clippy warnings, downstream crate compilation checks, and 80,000 randomized audited hands in `fuzz_tables`).

---

## Interleaved Before vs. After Benchmarks

Both unmodified baseline binaries (`bench_tables_baseline.exe`, `bench_replay_baseline.exe`) were compiled before any edits and executed interleaved back-to-back with the optimized binaries across 5 rounds on the same host (B0, O0, B1, O1, …, B4, O4).

### 1. `bench_tables` (5 interleaved rounds, seeds 2026–2030, `custom_hands = 2500`, `hu_deals = 1500` [= 3,000 HU hands])

| Scenario | Baseline Median (hands/s) | Optimized Median (hands/s) | Median Speedup | Paired-Round Median | Optimized Peak (hands/s) |
| --- | ---: | ---: | ---: | ---: | ---: |
| `custom_6max_random_ai` | 1,459.6 | **5,588.0** | **3.83×** | 3.76× | 7,311.7 |
| `custom_6max_bots` | 757.9 | **3,708.1** | **4.89×** | 4.88× | 4,854.6 |
| `custom_9max_random_ai` | 1,022.1 | **4,938.7** | **4.83×** | 4.94× | 6,835.8 |
| `hu_duplicate_mc200` | 7,032.1 | **49,601.3** | **7.05×** | 6.65× | 59,723.6 |
| `hu_duplicate_mc0` | 33,676.5 | **264,131.0** | **7.84×** | 7.84× | 299,105.7 |

### 2. `bench_replay` (5 interleaved rounds, `iters = 1000`, `hu_deals = 500` [= 1,000 HU hands])

| Scenario | Metric | Baseline Median | Optimized Median | Median Speedup | Paired-Round Median | Optimized Best |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| `replay_6max_preflop` *(Study replay lifecycle)* | µs/op *(lower is better)* | 503.3 µs | **181.4 µs** | **2.77×** | 2.66× | 168.5 µs |
| `hh_import_6max_full_hand` *(6-max 4-street HH replay)* | µs/op *(lower is better)* | 2,487.1 µs | **936.9 µs** | **2.65×** | 2.49× | 918.6 µs |
| `hu_duplicate_mc120_random` | hands/s | 12,573.1 | **71,722.1** | **5.70×** | 5.70× | 86,137.1 |
| `hu_duplicate_mc120_tag_vs_lag` | hands/s | 4,493.1 | **19,705.2** | **4.39×** | 4.05× | 20,251.9 |

> **Honest note on `bench_replay` latency:** The `replay_6max_preflop` and `hh_import_6max_full_hand` loops include caller-side `serde_json::json!({ ... })` payload construction and 4× / 16× full `serialize_session` JSON object materializations required by the existing `CustomTableManager` `Result<Value>` API contract. Because `serde_json::Map` (with `preserve_order`) allocates owned `String` keys per returned JSON object, JSON output materialization is now the dominant remaining cost of manual step-by-step replay; further reductions beyond ~2.7× would require non-`Value` internal replay entrypoints in `poketext-study` (out of scope for Track Q1 file ownership).

---

## Key Optimizations Implemented

### `src/fast_eval.rs` (new internal module)
- **Bit-parallel 5..7-card evaluator (`fast_eval_suits`):** Uses 4 suit rank-bitmasks (`[u16; 4]`) with bit-parallel rank multiplicity (`odd`, `ge2`, `quads`, `trips`), branchless `popcnt`+`cmov` flush detection, and a single compile-time 32 KB `static RANK_TABLE: [u32; 8192]` packing both `straight_high` and `top5` into one L1 cache lookup. Verified **100% bit-identical** to `poketext_core::cards::evaluate_hand` across 75,000 randomized 5/6/7-card hands + explicit edge cases.
- **Zero-allocation MC & exact equity (`fast_hu_equity`, `fast_estimate_equity_random`):** Stack-allocated `[Card; 52]` deck with in-place partial Fisher-Yates (no per-rollout deck resets), precomputed suit bitmasks for hole+board cards, river hero evaluation hoisting, and fast deterministic WyRand PRNG seeded from `StdRng::next_u64()` drawing 2 unbiased card indices per 64-bit RNG step.

### `src/util.rs`
- **Fast bit-exact `py_round`:** Exact IEEE-754 `f64::round_ties_even()` fast path (`(x * POW10[n]).round_ties_even() / POW10[n]`) whenever `x * 10^n` is outside `8 * ulp` of a half-integer boundary, with a zero-heap-allocation `StackBuf<64>` exact decimal fallback on near-ties (e.g., `2.675`, `1.005`). Verified bit-identical to the original `format!().parse::<f64>()` across 350,000+ values.
- **Zero-alloc card helpers:** Static `CARD_STRS: [&str; 52]` table (`card_static`), fast 2-byte ASCII `fast_card_from_str` (with core fallback for exact error strings), zero-alloc ASCII `parse_card_list`, stack-array `strength_bucket`, fast-path `fmt_g`, and 16-hex-chars-per-`u64` `short_hex`.

### `src/custom_table.rs`
- **Zero-alloc inner betting loop:** Replaced `BTreeSet<usize>` (`acted_this_street`), `HashMap<usize, f64>` (`acted_at_bet`, `last_stack_deltas`), and `HashSet<Card>` with compact `u16`/`u64` bitmasks and fixed `[f64; 9]` stack arrays (lazily synced into the public audit fields inside `inspect_session` for 100% Track A2 audit compatibility).
- **Eliminated redundant `GameState` builds:** Replaced `build_state_for_seat` in `apply_action`, `execute_action`, and `serialize_session` with stack `[LegalAction; 3]` (`legal_actions_for_seat`), zero-alloc `classify_node_key_session`, and `effective_stack_for_seat`. Cached and updated a single `GameState` in-place across turns and hands in `advance_turns`.
- **Lazy structured logs & events:** Stored compact `ActionLogEntry`, `EventEntry`/`EventText`, and `[Option<DecisionResponse>; 9]` using `Arc<str>` player IDs instead of eagerly constructing `serde_json::Map`s and `format!()` strings on every action.
- **O(1) compact `UndoSnapshot`:** Stored `actions_len` and `action_logs_len` (truncate on undo) instead of $O(N^2)$ cloning, packed `SeatUndo` (~80 bytes, `Copy`, inline 20-byte action label buffer), copy-on-write backup for rare mid-hand renames/swaps, and deferred deck shuffling in manual mode until needed.
- **Zero-clone `create_table` & pre-sized `serialize_session`:** Borrowed payload directly when no preset is specified; replaced `json!({ ... })` with `Map::with_capacity(...)`, static `position_str`, and stack-allocated `finish_hand` side-pot & showdown settlement.

### `src/match_runner.rs`, `src/baselines.rs`, `src/stats.rs`, `src/table_session.rs`
- **`match_runner.rs`:** Reused one `GameState` per hand in-place across all betting actions; skipped `action_logs`, `node_key`, `eff_spr`, and `won_sd_players` when `db.is_none()`; replaced `Vec` deck sampling with stack `[Card; 52]` `partial_shuffle` (identical RNG stream); hoisted agent names out of per-hand loop; delegated `exact_or_mc_hu_equity` and showdowns to `fast_eval`.
- **`baselines.rs`:** Switched `HeuristicBaseline::act` to `fast_card_from_str`, stack `[Card; 5]` board, `fast_estimate_equity_random`, precomputed `tier: String`, and zero-alloc active-opponent count; cached `last_hand_id` in `NonStationaryTiltBaseline`.
- **`stats.rs`:** Replaced per-deal `Vec<&HandOutcome>` in `summarize_match` with fixed `DealSlot` structs, pre-sized vectors, and single-pass street EV accumulation.
- **`table_session.rs`:** Switched to stack deck dealing, `card_static`/`card_str`, and `fast_eval_hole_board`.

---

## Verification Results

1. **Unit & Integration Tests (`cargo test -p poketext-tables --release`):** **32 / 32 passed** (10 unit tests including 75k-hand `fast_eval` bit-exact parity, 350k-value `py_round` bit-exact parity, and undo+rename+`action_logs` schema regression test; 9 `custom_table` tests; 5 `evaluation` tests; 8 `invariants_a2` tests).
2. **Lints (`cargo clippy -p poketext-tables --all-targets -- -D warnings`):** **0 warnings / 0 errors**.
3. **Downstream Workspace Check (`cargo check -p poketext-study -p poketext-desktop -p poketext-bench`):** **Passed** with 0 errors.
4. **Randomized Invariant Campaign (`cargo run -p poketext-tables --example fuzz_tables --release -- 659918 60000 10000`):**
   - **60,000** randomized 2–9 player custom hands (**434,588** audited actions, **36,217** showdowns, **62,853** side pots, **2,869** split pots, **10,796** closed-raise checks, **13,048** short all-in raises, **734** sampled undo-restore-replay checks, **607,538+** lifecycle mutations; settlement residual `-3.37e-11` chips) — **0 invariant violations**.
   - **10,000** HU duplicate deals (**20,000** HU hands, **3,480** showdowns, **16,520** fold wins, **143** ties, **6,734** rake cap hits, **10,000** pairing checks) — **0 invariant violations**.
