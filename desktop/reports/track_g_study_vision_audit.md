# Track G — Deep Robustness, Edge-Case & Fuzz Audit Report (`poketext-study` & `poketext-vision`)

**Date:** 2026-12-20  
**Scope:** `desktop/crates/poketext-study` & `desktop/crates/poketext-vision` (reference spec: `src/poketext/`)  
**Toolchain:** GNU Rust (`x86_64-pc-windows-gnu`), `CARGO_TARGET_DIR=target-study2`

---

## 1. Executive Summary

Both crates were audited line by line against the Python reference specification and subjected to deterministic randomized fuzzing, adversarial input suites, strict policy verification, and release throughput benchmarking:

- **14 real bugs / edge-case defects found and fixed** (9 in `poketext-study`, 5 in `poketext-vision`), each locked down with dedicated regression tests.
- **Zero panics** across **12,000 fuzzed inputs**:
  - **5,000** mutated PokerStars/GGPoker hand histories (seed `0x5EED_F022_2026`)
  - **2,000** arbitrary synthetic UTF-8 byte/character streams (seed `0x5EED_F022_2026`)
  - **5,000** adversarial vision extraction JSON payloads (seed `0x7151_0AF0_2026`)
- **Strict policy check passed:** Zero filesystem watcher, zero background polling, and zero background threads in `poketext-vision` folder import (`list_images` and `read_image_file` are strictly on-demand, non-recursive, newest-first).
- **Parser throughput improved by +20.6%** while hardening:
  - Baseline (before edits): **5,000 hands (5.31 MB) in 435.24 ms → 11,488 hands/sec**
  - Final (after fixes & hot-path optimization): **5,000 hands (5.31 MB) in 360.95 ms → 13,852 hands/sec**
- **Verification:** `cargo test -p poketext-study -p poketext-vision --release` passes **104 / 104 tests** (75 study + 29 vision), and `cargo clippy -p poketext-study -p poketext-vision --all-targets -- -D warnings` reports **0 warnings**.

---

## 2. Bugs Found, Fixed & Intentional Improvements Over Python Spec

### 2.1 `crates/poketext-study`

| ID | File | Defect / Edge Case | Fix & Regression Coverage |
|---|---|---|---|
| **S1** | `src/history/parser.rs` | `parse_amount` + `round6`: huge finite numbers (e.g., `1e305`) passed `val.is_finite()` and then overflowed `(val * 1_000_000.0)` to `f64::INFINITY`, causing `Inf`/`NaN` (`Inf - Inf`) inside `ParsedHand`. | Made `round6` skip scaling when `value.abs() >= 1e15` (already integral) and return `0.0` on non-finite inputs; rejected `val > 1e100` in `parse_amount`. Tested in `test_parse_amount_extreme_overflow_and_invalid_inputs` + fuzzer. |
| **S2** | `src/history/parser.rs` | `RE_SEAT`: lazy `(?P<name>.+?)` misparsed names with parenthesized numbers like `Seat 2: Ace (100) ($250,000.00 in chips)` as `name = "Ace"`, `stack = 100.0`. | Added `RE_SEAT_IN_CHIPS` (greedy `name` before `(<amt> in chips)`) tried before greedy `RE_SEAT`. Tested in `test_adversarial_player_names_unicode_colons_brackets_parens_currency`. |
| **S3** | `src/history/parser.rs` | Chat lines (e.g., `José said, "foo: folds"` / `"I collected $999 from pot"`) false-matched `RE_ACTION` / `RE_COLLECTED`, aborting valid hands as unknown player actions. Player names containing `: <verb>` (e.g., `foo: calls`) failed lazy `RE_ACTION`; dead-blind warning truncated names containing `:` via `split_once(':')`. | Ignored chat lines matching `RE_CHAT` (`said, "`); added seated-player greedy fallback `RE_ACTION_GREEDY` when lazy `RE_ACTION` captures a non-seated prefix; built dead-blind warning suffix from `verb` + `rest`. Tested in `test_adversarial_player_names_unicode_colons_brackets_parens_currency` and `test_run_it_twice_first_board_second_board_and_standalone_dead_blind`. |
| **S4** | `src/history/parser.rs` | `RE_DEALT` was unanchored and lazy, so Hero names with brackets (`Dealt to Hero [PRO] [A♠ K♦]`) captured `[PRO]` as hole cards and failed with `invalid card "PRO"`. | Anchored `RE_DEALT` to end of line (`\[(?P<cards>[^\]]*)\]\s*$`). Tested in `test_adversarial_player_names_unicode_colons_brackets_parens_currency`. |
| **S5** | `src/history/parser.rs` | `RE_SUMMARY_SHOWED` used `(?:\([^)]*\)\s+)*`, stripping parenthesized suffixes from player names (`Seat 2: Ace (100) (small blind) showed [Ah Qh]` recorded `"Ace"` instead of `"Ace (100)"`). | Restricted optional role tags to `(?i)(?:\((?:button|small blind|big blind)\)\s+)*`. Tested in `test_adversarial_player_names_unicode_colons_brackets_parens_currency`. |
| **S6** | `src/history/parser.rs` | Fast-Fold / hyphenated / dotted headers (`PokerStars Fast-Fold Hand #FF-998877:`, `PokerStars.eu Hand #...`), `GGPoker Hand #RC...`, and leading-dot header blinds `($.50/$1.00)` failed header/site/blind matching. | Broadened label (`[A-Za-z][A-Za-z0-9' .-]*?`), hand ID (`[A-Za-z0-9_-]+`), `site_of` (`ggpoker`), and `RE_BLINDS` (`\d[\d.,]*\|\.\d+`). Tested in `test_zoom_eu_ggpoker_headers_and_leading_dot_blinds`. |
| **S7** | `src/history/parser.rs` | (a) `*** FIRST BOARD ***` / `*** SECOND BOARD ***` run-it-twice headers were ignored instead of keeping the first board + emitting the `rit` warning. (b) Single-bracket full turn/river boards (`*** TURN *** [Qc Jh Ts 2d]`) triggered `self.board.extend(cards)` without checking `cards.len() == 1`, producing 7-card boards and failing. (c) Standalone `posts dead small blind $X` and `posts big blind ante $X` were unparsed. | Added `BOARD` to `RE_STREET_TITLE` (and `rit` warning on `FIRST\|SECOND\|THIRD Board` in summary), required `cards.len() == 1` before extending `self.board`, and added `RE_POST_DEAD_SINGLE` + big-blind-ante support in `RE_POST_ANTE`. Tested in `test_run_it_twice_first_board_second_board_and_standalone_dead_blind` and `test_adversarial_player_names_unicode_colons_brackets_parens_currency`. |
| **S8** | `src/study/replay.rs` | (a) `next_target` treated short-stacked **all-in** players (`status == "all_in"` or `final_bets >= stack`) as requiring an intermediate raise before a larger bettor, causing `reconstruct_street_actions` to stop early at Hero with wrong committed amounts (e.g., SB bet `1.6667` instead of `10.0` when BB was all-in for `5.0`). (b) `forced_bets(0, ...)` panicked on `% 0` and `button_seat == usize::MAX` could overflow. (c) Non-finite `small_blind_bb` or `"NaN"`/`"inf"` seat fields were not rejected/sanitized. | Excluded all-in seats from intermediate-raise insertion in `next_target`, guarded `forced_bets` against `n == 0` and overflow, rejected non-finite/negative `small_blind_bb`, and sanitized non-finite JSON numbers in `value_as_f64_or` + `clean_round`. Tested in `test_replay_preflop_hu_straddle_limps_4bet_allin_and_invalid_inputs`. |
| **S9** | `src/study/compare.rs`, `src/study/service_helpers.rs`, `src/history/importer.rs` | (a) `value_as_f64` / `value_as_f64_strict` accepted `"NaN"` and `"inf"` strings; `classify_hero_action` did not reject non-finite floats; `clean_round` could overflow `round_to` on huge values. (b) In `compare_with_strategy`, tied #1 positive strategy frequencies (e.g., `check: 0.35, bet_33p: 0.35, bet_75p: 0.30`) classified one tied action as `"principal"` and the other as `"mixta"` purely by alphabetical map order. (c) `importer.rs` did not guard `create_payload` against non-finite `big_blind`/`stack_bb` or duplicate dealt-in player names, and used non-saturating `offset + chunk.len()`. | Rejected all non-finite floats cleanly; guarded `clean_round` and `big_blind.is_finite()`; classified exact positive max-frequency ties symmetrically as `"principal"` (intentional improvement over Python dict insertion-order tie-breaking); guarded `importer.rs` against duplicate player names and non-finite blinds/stacks with saturating `next_offset`. Tested in `test_compare_and_evaluate_decision_edge_cases` and `test_importer_walk_observer_corrupt_isolation_and_edge_offsets`. |

*Note on observer hands in `history/importer.rs`:* Hands with no Hero hole cards (`Dealt to Hero [...]` absent) are cleanly rejected by the `manual`-deck simulator with `status: "failed"` (matching Python `importer.py` + `custom_table.py`, which awaits `hero_cards`) and isolated from valid hands in the same batch.

### 2.2 `crates/poketext-vision`

| ID | File | Defect / Edge Case | Fix & Regression Coverage |
|---|---|---|---|
| **V1** | `src/draft.rs` | Extreme finite numbers (`big_blind = 1e-309` → `factor = Inf`, `0 * Inf = NaN`; `stack = 1e307` → `round_bb`/`round4` overflow to `Inf`) caused `serde_json` to silently serialize `NaN`/`Inf` as `null` in `stack_bb`, `street_bet_bb`, `small_blind`, `big_blind`, `initial_pot_bb`. | Guarded `round_bb` / `round4` against overflow, guarded `to_bb` / `start_bb` / `start_pot` / `dead_bets` finiteness. Tested in `test_extreme_numbers_tiny_bb_huge_stack_nan_inf_negative_never_produce_null_or_nan` + fuzzer. |
| **V2** | `src/draft.rs` | **Found by 5,000-payload fuzzer:** Ultra-small positive blinds (e.g. `1e-309` when `stack_units == "big_blinds"`) passed `pos_num` (`> 0`) and then rounded to `0.0` via `round4(sb)`, producing a `0.0` blind in the simulator draft. | Filtered `sb_raw` and `bb_raw` with `round4(x) > 0.0` (and `(1.0 / b).is_finite()` for BB), falling back cleanly to `bb / 2` or `0.5 / 1.0` with warning. Verified across all 5,000 fuzzed payloads. |
| **V3** | `src/draft.rs` | A villain seat appearing before `hero_seat` with a hallucinated duplicate card stole Hero's hole card from `used`; villain `hole_cards` with >2 cards (e.g. 3 cards) was silently truncated to 2 cards; invalid/colliding villain `hole_cards` was dropped with no warning. | Reserved/validated Hero's hole cards against the board before processing villains; enforced `arr.len() == 2` for villain `shown_cards`; emitted an explicit Spanish warning when villain shown cards are unreadable or duplicated. Tested in `test_villain_before_hero_cannot_steal_hero_cards_and_3card_villain_rejected`. |
| **V4** | `src/draft.rs` | When a player's `stack` was unreadable (`null`) but their visible `bet` was `> 100 bb` (e.g. `150 bb`), `start_bb` defaulted to `100.0`, producing an inconsistent draft where `stack_bb (100) < street_bet_bb (150)`. | Used `100.0_f64.max(bet_bb)` when `stack` is unreadable so `stack_bb >= street_bet_bb` always holds. Tested in `test_extreme_numbers_tiny_bb_huge_stack_nan_inf_negative_never_produce_null_or_nan`. |
| **V5** | `src/folder.rs` | (a) `list_images` included hidden dotfiles like `.hidden.png` and macOS AppleDouble metadata files (`._*.png`) that are not real images; `as u64` on `u128` millis could truncate on extreme dates. (b) `read_image_file` trusted file extensions without validating image magic bytes, allowing corrupt/HTML/truncated `.png` files through. | Skipped dotfiles (`name.starts_with('.')`) in `list_images` and used saturating `u64::try_from(...).unwrap_or(u64::MAX)`. Added `sniff_image_media_type` (PNG/JPEG/WEBP/GIF magic bytes) in `read_image_file`, returning `400` on corrupt/truncated images and returning the true sniffed MIME type even for misnamed files (e.g. JPEG saved as `.png`). Tested in `test_folder_empty_hidden_unicode_mixed_case_timestamp_ties_and_corrupt_files`. |

---

## 3. Fuzz, Stress & Throughput Suites Added

### 3.1 `crates/poketext-study/tests/test_audit_robustness_and_fuzz.rs` (10 tests)
- `test_adversarial_player_names_unicode_colons_brackets_parens_currency`: UTF-8 BOM, CRLF, Fast-Fold header, `$1,250.50` comma stakes, player names `Hero [PRO]`, `Ace (100)`, `foo: calls`, `José $€£ García`, chat injection lines, single-bracket turn/river boards, Unicode card suits.
- `test_zoom_eu_ggpoker_headers_and_leading_dot_blinds`: `PokerStars Zoom`, `PokerStars.eu`, `GGPoker`, and `($.50/$1.00)`.
- `test_run_it_twice_first_board_second_board_and_standalone_dead_blind`: `FIRST BOARD` / `SECOND BOARD`, `FIRST Board` / `SECOND Board` summary lines, `posts big blind ante`, `posts dead small blind` with colon-bearing player name.
- `test_parse_amount_extreme_overflow_and_invalid_inputs`: `1e305`, `1e310`, `NaN`, `inf`, negatives, European/US separators, empty/punct-only tokens.
- `test_9max_walk_hand_and_all_in_every_street`: 9-max folded-to-BB walk hand accounting.
- `fuzz_parser_5000_mutated_hands_and_2000_arbitrary_strings_zero_panics`:
  - **PRNG:** SplitMix64, seed `0x5EED_F022_2026`
  - **Samples:** 5,000 randomly mutated hand histories (truncation, line deletion/duplication/shuffling, adversarial junk injection, char-boundary corruption, currency/card mutations, BOM/CRLF) + 2,000 arbitrary synthetic UTF-8 streams.
  - **Invariants checked on every `Ok(hand)`:** finite non-negative blinds/antes/straddles/stacks/posts/actions/collected/uncalled/pot/rake, `big_blind > 0`, valid board size `0|3|4|5`, clean JSON roundtrip.
- `test_replay_preflop_hu_straddle_limps_4bet_allin_and_invalid_inputs`: `forced_bets(0, ...)` & `usize::MAX`, non-finite/negative blinds & JSON strings, HU limp, 6-max 4-bet pot, short-stack 5bb all-in for less on river.
- `test_compare_and_evaluate_decision_edge_cases`: zero-EV ties, negative-EV ties, max-frequency strategy ties, non-finite inputs (`NaN`/`inf`/`"NaN"`/`"inf"`), extreme stack depths (5bb & 300bb), missing `all_in` fallback, multi-size strategy maps.
- `test_importer_walk_observer_corrupt_isolation_and_edge_offsets`: mixed batch (leading garbage, walk hand, duplicate-card hand, observer hand, dead-blind hand, valid showdown), `NaN`/`inf` rake options, offset beyond EOF, synthetic invalid `ParsedHand` (`bb = 0`, duplicate names), SQLite `hand_exists` & zero leaked sessions.
- `bench_parser_throughput_5000_hands`: 5,000 mixed PokerStars + GGPoker hands (5.31 MB).

### 3.2 `crates/poketext-vision/tests/test_audit_robustness_and_fuzz.rs` (7 tests)
- `test_strict_policy_no_watcher_or_polling_in_folder_module`: audits `Cargo.toml` and `src/folder.rs` to verify zero watcher/async dependencies (`notify`, `watchexec`, `hotwatch`, `tokio`) and zero thread/watch/poll loops.
- `test_villain_before_hero_cannot_steal_hero_cards_and_3card_villain_rejected`: hero card priority over villain duplicates, 3-card villain rejection + warnings.
- `test_extreme_numbers_tiny_bb_huge_stack_nan_inf_negative_never_produce_null_or_nan`: `1e-309` BB, `1e307` stacks/blinds/pots, negative/`"NaN"`/`"inf"` strings, unreadable stack with `150 bb` bet.
- `test_more_than_9_seats_missing_hero_button_and_non_object_inputs`: 12 seats with >32-char duplicate names, missing hero/button fallback warnings, non-object JSON & `<2` seat 422 refusals.
- `fuzz_vision_5000_adversarial_json_payloads_zero_panics_and_invariants`:
  - **PRNG:** SplitMix64, seed `0x7151_0AF0_2026`
  - **Samples:** 5,000 randomized adversarial extraction + hints payloads (random seat counts 0..12, mixed types, duplicate/invalid cards, extreme/non-finite/negative numbers, duplicate/empty/long names, random streets/boards).
  - **Invariants checked on every `Ok(out)`:** `2..=9` seats, unique non-empty names `<= 32` chars, finite `small_blind > 0`, `big_blind > 0`, `ante >= 0`, `stack_bb >= 1.0`, `0 <= street_bet_bb <= stack_bb`, valid `button_seat < n` & `hero_seat < n`, zero duplicate cards across board/hero/revealed seats, board length matches `street`.
- `test_backend_malformed_outputs_and_payload_validation`: non-object `structured_output` (502), refusal (422), rate-limit (429), `max_tokens` (502), broken JSON (502), non-object request payload (400), non-poker-table refusal (422).
- `test_folder_empty_hidden_unicode_mixed_case_timestamp_ties_and_corrupt_files`: empty dir, file-as-dir (400), mixed-case `.PNG`/`.JPG`/`.JPEG`/`.WEBP`, Unicode filenames (`♠`, `日本語`, `español`), hidden dotfiles (`.hidden.png`, `._appledouble.png`), unsupported extensions, subfolders (non-recursive), symlinks (broken + dir symlink), equal-timestamp deterministic ordering, corrupt HTML/truncated JPEG/truncated WEBP (400), misnamed JPEG-as-`.png` MIME sniffing, >5 MiB valid-header PNG (413).

---

## 4. Parser Throughput Benchmark (Before vs After)

Workload: 5,000 synthetic mixed PokerStars + GGPoker cash NLHE hands (`5.31 MB`, release build, `--test-threads=1`):

| Measurement | Elapsed (ms) | Throughput (hands/sec) | Delta |
|---|---:|---:|---:|
| Baseline (pre-audit) | 435.24 ms | 11,488 hands/sec | — |
| Post-audit + hot-path optimizations (`Cow` normalization, zero-alloc fast path in `parse_amount`, fast `folds`/`checks` path, zero `Vec<&str>` line allocation) | **360.95 ms** | **13,852 hands/sec** | **+20.6% faster** |

---

## 5. Verification Commands & Results

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = "target-study2"
Set-Location C:\Users\pluka\.t3\projects\poketext\desktop

# 1. Clippy (strict -D warnings across all targets)
cargo clippy -p poketext-study -p poketext-vision --all-targets -- -D warnings
# Result: 0 warnings, exit code 0

# 2. Full release test suite (existing + new audit/fuzz/regression tests)
cargo test -p poketext-study -p poketext-vision --release
# Result: 104 passed, 0 failed (poketext-study: 75 passed; poketext-vision: 29 passed), exit code 0

# 3. Isolated 5,000-hand release throughput measurement
cargo test -p poketext-study --release --test test_audit_robustness_and_fuzz bench_parser_throughput_5000_hands -- --nocapture --test-threads=1
# Result: Parsed 5000 hands (5.31 MB) in 360.95 ms => 13852 hands/sec, exit code 0
```
