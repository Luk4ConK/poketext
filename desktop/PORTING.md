# Poketext Desktop — Rust port plan (director: Claude Opus 5.5)

Goal: a native Windows 11 x64 desktop app that does everything the web console
(`src/poketext/server/static/*` + the Python backend in `src/poketext/`) does, with the
backend rewritten in Rust for speed. UI = the existing HTML/CSS/JS, hosted by Tauri 2
(WebView2). The JS keeps calling `/v1/...` and a Rust custom protocol answers those calls
in-process (no Python, no localhost HTTP server).

The Python tree is the SPEC. Port behaviour faithfully (same JSON keys, same defaults, same
error messages where tests check them). Do NOT modify anything outside your own folder
unless this file says so. Never edit `src/`, `tests/` or other agents' crates.

## Working rule (from the user, applies to all work)
Quality over speed. There is no time pressure: run long builds, fuzz runs and benchmarks to
completion, never cut iterations or sample sizes to save time, and verify every claim before
reporting it. This is about HOW we develop: the program itself must be fast. Runtime performance
is a requirement: measure release benchmarks before/after changes to hot paths and treat
regressions as bugs.

## Toolchain (already installed)
- `%USERPROFILE%\.cargo\bin\cargo.exe`, Rust 1.100, host **x86_64-pc-windows-gnu** (no MSVC on this PC).
  In Git Bash: `export PATH="$HOME/.cargo/bin:$PATH"`.
- Use YOUR OWN target dir so parallel agents don't block each other:
  `CARGO_TARGET_DIR=target-<crate-name>` (e.g. `target-engine`). Run cargo from `desktop/`.
- Build/test only your crate: `cargo test -p <crate>`; also `cargo clippy -p <crate>` before finishing.
- Add dependencies in YOUR crate's `Cargo.toml` only (do not edit the root `Cargo.toml`;
  `workspace = true` entries listed there may be reused). Prefer pure-Rust crates (GNU toolchain).
- No git commits.

## Frozen contracts (`crates/poketext-core`, owned by the director)
- `cards`: `Card = u8` (rank = id>>2, suit = id&3), `card_from_str`, `card_to_str`,
  `canonical_hand_name`, `combos_for_canonical`, `ALL_COMBOS`, `combo_index`,
  `evaluate_hand` (bit-identical scores to Python), `hand_category_name`, `estimate_equity`,
  `seeded_rng`. RNG streams differ from CPython: tests must assert properties/tolerances, not
  exact Python random draws.
- `schema`: `Street`, `ActionType`, `ActionEvent`, `LegalAction`, `SeatState`, `GameState`
  (`from_value`/`to_value` = Python `from_dict`/`to_dict`), `DecisionResponse`
  (`StrategyMap` = ordered `Vec<(String,f64)>`), `classify_node_key`, `position_name_for`, `json_f64`.
- Traits: `Decider` (router), `OpponentModel` (modeler), `HandStore` + `HandRecord`/`TableRecord` (db).
- Errors: `PoketextError::{InvalidInput→400, NotFound→404, Other→500}`.
If you need a contract change, write it under "Contract requests" at the end of this file and
work around it locally meanwhile; do not edit poketext-core yourself.

## Crates and owners (wave 1, in parallel)
| Crate | Python spec | Tests to port | Owner |
|---|---|---|---|
| `poketext-engine` | engine/* (ranges, isomorphism, subgame_cfr, postflop_solver, preflop, router, backends, grid), native/dcfr_core.cpp → pure Rust + rayon, protocol/acpc.py | test_cards_and_ranges, test_dcfr_and_evaluation (solver parts), test_rnr_rake_and_isomorphism, test_native_kernel, ACPC part of test_acpc_and_api | Codex gpt-6-luna (xhigh) |
| `poketext-storage` | storage/db.py (rusqlite, SAME schema, opens existing `data/poketext.db`), modeling/opponent.py (impl `OpponentModel`), impl `HandStore` | test_storage_and_modeling | Claude Sonnet 5.5 |
| `poketext-study` | history/parser.py, study/compare.py, study/replay.py (pure parts) | test_hand_history_parser, pure parts of test_study | Antigravity Gemini Neon |
| `poketext-tables` | server/table_session.py, server/custom_table.py, evaluation/{baselines,stats,match_runner}.py (use `Arc<dyn Decider>`, `Option<Arc<dyn HandStore>>`, `Option<Arc<dyn OpponentModel>>`; test with a stub Decider) | test_custom_table, evaluation parts of test_dcfr_and_evaluation | Claude Opus 5.5 |
| `poketext-vision` | vision/screenshot_reader.py (Claude Code CLI backend `claude -p` + Anthropic API backend over HTTPS), plus folder batch listing (see below) | test_screenshot_reader | Antigravity Gemini Carbon |
| `app` (`poketext-desktop`) | Tauri 2 shell, custom protocol serving `ui/` + `/v1/*` routing (port of server/api.py), UI changes | test_acpc_and_api (API parts), test_mvp_end_to_end | Codex gpt-6-luna (high) |

Wave 2 (director, after wave 1): `study::service` + `history::importer` (need tables + storage),
API wiring of every route, end-to-end tests, release build + installer.

## Screenshot folder feature (scope decided by the director)
Add a **"Importar carpeta"** option to the screenshot import: the user picks a folder once
(remembered in settings), the app lists the images in it (png/jpg/jpeg/webp, newest first) and,
on an explicit click of "Analizar carpeta", queues them all through the existing reader — the same
post-session review flow that already exists for multiple files, without choosing files one by one.
Out of scope, do NOT build: a filesystem watcher, polling, or any automatic analysis triggered by
a new file appearing. The project's stated scope (README) is post-session review only, with no
automatic screen capture; analyzing new screenshots as they are taken would turn the study tool
into live real-time assistance.

## Status (2026-12-20)
Wave 1 and wave 2 are complete: every crate is ported, every `/v1/*` route of `server/api.py` is
wired in `app` (see app/WIRING.md), and `cargo test --workspace --release` passes 147 tests.
Release benchmarks (Rust kernel vs. the old C++ DLL): 108.7M 7-card evals/s (13.3M),
river 100x100 0.27 ms (0.38), turn 0.70 ms (0.83), flop sampled 1.79 ms (5.8), flop exact 5.98 ms (23).

## Contract requests
(append here)
