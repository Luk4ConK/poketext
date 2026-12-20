# Track F — Desktop app audit, RNR wiring, frontend/backend contract, real-engine E2E

Scope: `desktop/app/**` only (Python tree `src/poketext` is the spec). Date: 2026-12-20.
Result: **22/22 tests pass** in release and in debug, 15 consecutive release runs are green, and
clippy reports **0 warnings** (`-D warnings`, dev and release). A Python-vs-Rust replay of the same
request sequence shows **identical HTTP status codes on every route** (the only exception is
`/v1/vision/status`, which exists only in the desktop app).

## 1. Starting state

A cancelled earlier attempt had already:
- set `router.enable_rnr = true` on the main router and `advisor.enable_rnr = false` in
  `NativeServices::from_db` (Bug A was fixed in code);
- written `src/e2e_tests.rs` (7 tests). 3 of them failed. All 3 failures came from wrong
  expectations, not app bugs:
  - **HU table**: the test assumed stacks include the payout after a hand ends. `table_session.py`
    shows pre-payout stacks and restarts both players at `starting_stack_bb` every hand.
  - **6-max**: the test ignored the `custom_table.py` auto-rebuy rule. At the next hand, bots under
    25bb (and any seat under 1bb) are reset to their initial stack.
  - **decide**: the test asserted the Python tier name `flop_depth_limited_dcfr`. The Rust engine
    emits `dcfr_flop_solver` (engine issue, §5).

I rewrote the tests against the Python invariants and added the contract and transport tests below.

## 2. Wiring parity (Bugs A, B, C)

| Item | Python spec | Desktop (verified) | Evidence |
|---|---|---|---|
| A. Adaptive RNR | `cli.py serve`: main router `enable_rnr = not --disable-rnr` (True); `DecisionHTTPServer` advisor `enable_rnr=False`, mixed, seed 777 | `from_db`: main `enable_rnr = true`; advisor `enable_rnr = false`, mixed, seed 777 | `e2e_hu_interactive_table…`: struct flags, `/v1/health.rnr_enabled`; behavioural: every AI postflop decision carries `metadata.villain_id == "E2E_Human"` (RNR query ran), and **no** advisor decision ever carries `villain_id` or `rnr_active=true`; main-router `total_requests` grows by exactly the number of AI actions (the advisor never counts). `e2e_decide…`: RNR activates on flop/turn/river vs a seeded calling station (`rnr_activations == 3`) |
| B. Study isolation | private `study_table_manager = CustomTableManager(..., seed=4242)` | `StudyService::with_decider` builds its own `CustomTableManager` (`STUDY_SEED = 4242`) | `e2e_hand_history_import…`: after 3 imported hands with hero review, a re-import and a direct `/v1/study/review`, `/v1/custom-table/sessions` lists exactly the one live table |
| C. Enriched fields | `/v1/players` rows, `/v1/players/<id>` node `rnr_p`/`rnr_reason`/`confidence_gap`, metrics | All Python keys are present. Extras: `table_format` (players rows + profile), `avg_turn/flop/postflop_exploitability_pct_pot` (metrics) | `assert_keys` on every response type in the E2E tests, plus the replay diff (§4). Today the UI reads none of the extra fields: they are exposed but not displayed |
| Folder policy | — (desktop feature) | No watcher, no polling; analysis only on the "Analizar carpeta" click | `e2e_ui_has_no_automatic_folder_analysis` (static check of `app.js`); `e2e_health_settings…` (a file added later causes no decision or analysis and only shows up in the next explicit listing, newest first) |

Known remaining difference: Python's advisor shares the solver objects, including the flop cache,
with the main router. The Rust routers own their solvers, so `/v1/health` cache counters only count
the main router. This affects counters, not decisions.

## 3. Frontend → backend route audit (`ui/app.js`, 37 calls)

`e2e_ui_contract_every_frontend_route_is_wired` scans `app.js` (compiled in with `include_str!`),
pins this exact set, and sends each call through `route_raw`/`route` to a real `NativeServices`.
Every call must reach a handler: no `Unknown route`, no 501. Every id-free GET must return 200.

| UI area | Method + path | Request keys sent by UI | Response keys read by UI | Backend | Covered by |
|---|---|---|---|---|---|
| Header | GET `/v1/health` | — | `version, native_cpp_available, db_connected, rnr_enabled, flop_cache_*` | `NativeServices::health` | HU, health tests |
| Header | GET `/v1/metrics` | — | `rnr_activations, flop_cache_*, latency_p50_ms, latency_p95_ms` | `router.metrics()` + cache counters | HU, decide tests |
| Mesa HU | POST `/v1/table/new` | `human_id, starting_stack_bb, rake_pct, rake_cap_bb, advisor_enabled, session_id` | all 26 `serialize_session` keys | `InteractiveTableManager::start_hand` | HU test |
| Mesa HU | POST `/v1/table/action` | `session_id, action, amount, advisor_enabled` | same | `apply_human_action_payload` | HU test |
| Solver Lab | POST `/v1/solve/spot` | `board, oop_range, ip_range, pot, effective_stack, acting_player, bet_sizes, rake_pct, rake_cap, iterations, rnr_p, villain_bias, compare_gto_vs_rnr` | 21 keys incl. `grid_13x13`, `gto_comparison`, `isomorphic_flop`, `cache_hit` | `heavy::solve_spot` | solver test |
| Jugadores | GET `/v1/players` | — | `player_id, hands_played, dominant_archetype, archetype_probs, hud_stats, drift_alert, session_net_bb` | db + modeler | HU, 6-max tests |
| Jugadores | GET `/v1/players/<id>` | — | profile + `node_posteriors.*.{rnr_p, rnr_reason, confidence_gap}`, `sizing_tells` | modeler + `rnr_guidance` | HU, decide tests |
| Pool | GET `/v1/pool` | — | `pool_priors, recent_hands` | db | HU, 6-max tests |
| Arena | GET `/v1/benchmarks` | — | `benchmarks[].{name, summary}` | db | bench test |
| Arena | POST `/v1/benchmarks/run` | `opponent, deals, rake_pct, rake_cap_bb, seed, ab_compare_rnr` | `arm_a_gto, arm_b_rnr, villain_profile_after_match` | `heavy::run_benchmark` | bench test |
| Simulador | GET `/v1/custom-table/presets`, `/sessions`, `/<id>` | — | presets map; session rows; full session | `CustomTableManager` | 6-max test |
| Simulador | POST `/v1/custom-table/{create, next-hand, action, step, options, live-patch, undo, cards, showdown}` | as in the UI bodies (`session_id`, `preset`, seats, `auto_next_hand`, `simulate_manual`, `target`, `cards`, `auto_deal`, `seat_cards`, `winner_seat`, …) | 46 session keys, 29 seat keys | `CustomTableManager::dispatch` | 6-max test + contract test + replay diff |
| Simulador | POST `/v1/custom-table/players/{add, remove, rebuy, swap, update}` | `session_id, seat, player_id, controller, stack_bb, add_bb, apply_mode, …` | session | same | 6-max test + replay diff |
| Estudio | GET `/v1/study/reviews?limit=&source=` | query | `reviews[]` (24 keys), `summary.{total, by_verdict, by_street, by_action}` | `StudyService::list_reviews_query` | study test |
| Estudio | POST `/v1/study/review`, `/v1/study/reviews/delete` | `draft, hero_action, source, source_ref, notes` / `id` | `id, spot, hero_action, advisor, comparison, replayed_actions, warnings` / `deleted` | `StudyService::handle_post` | study test |
| Importador | POST `/v1/history/import` | `text, offset, limit, review_hero_decisions, rake_pct, rake_cap_bb` (UI loops on `next_offset`) | `total_hands, imported, duplicates, failed, reviews_created, results[], sites, heroes, parse_errors, offset, next_offset` | `import_hand_histories` | study test |
| Capturas | POST `/v1/vision/screenshot` | `image_base64, media_type, hints` | `draft, warnings, uncertain_fields, …` | `poketext_vision::read_screenshot_payload` | contract test (validation path; no network) |
| Carpeta | GET `/v1/vision/folder/list`, POST `/folder/select`, `/folder/read` | `folder` / `name` | `folder, images[].{name, modified(s)}` / `name, media_type, image_base64` | `api::route` (desktop) | health/folder test |
| Ajustes | GET/POST `/v1/settings/database` | `path` | `database_path` | `api::route` (desktop) | health/folder test |

Routes not called by the UI (API only): `/v1/decide`, `/v1/decide/acpc`, `/v1/vision/status`,
`/v1/custom-table/players/sit-out`. All are covered by the decide test or the replay diff.

## 4. Python-vs-Rust replay diff

Tool: `app/examples/api_bridge.rs` serves the desktop route table over stdin/stdout. It compiles
`src/api.rs` and `src/heavy.rs` verbatim and goes through `route_raw`, like the WebView.
`app/scripts/contract_diff.py` runs one scenario (~110 requests: every route, the HU and 6-max
lifecycles, solver, decide/ACPC, import/study, benchmark, and error cases) against the Python
`DecisionHTTPServer` (temp DB, RNR on) and against the bridge, then diffs per step: status codes,
missing and extra JSON key paths, and value types. A separate set of 22 malformed-input probes was
also compared.

- **Status codes**: identical on every step and on all 22 edge probes. The one exception is
  `GET /v1/vision/status`, which is desktop-only (Python answers 404).
- **Top-level and nested response keys** of every app-owned response (health, metrics, players,
  profile, pool, benchmarks, table, custom session/seat/session-row, solve/spot, study, import):
  no Python key is missing. Extras are only `table_format` and the per-street metrics.
- **Remaining missing keys are all inside engine decision objects** (`metadata`, `strategy`,
  `action_evs`, `tier_counts`, `tier_usage`), produced by `poketext-engine` (§5).
- Data-dependent differences, checked and not bugs: `side_pots[]` and `ev_by_final_street.flop`
  depend on which hands happened; `sizing_tells.overbet.avg_shown_strength` is null exactly when
  `shown_count == 0` in both. Arms A and B of the benchmark are identical in both languages, because
  on a fresh DB the RNR gate never opens within 20 hands.

## 5. Engine-owned divergences found (NOT fixed: outside Track F ownership)

These come from `crates/poketext-engine/src/router.rs` and should go to the engine owner:

1. **Tier names**: Rust emits `dcfr_flop_solver` / `dcfr_turn_solver`, while Python emits
   `flop_depth_limited_dcfr` / `turn_depth_limited_dcfr`. This shows up in decisions,
   `metrics.tier_counts` and benchmark `tier_usage`. App mitigation: label aliases in
   `ENGINE_TIER_LABELS`. Tests accept either name but require a UI label.
2. **Postflop decision metadata missing**: `oop_combos`, `ip_combos`, `pot_before_street`,
   `gto_safety_exploitability_pct` (river/turn/flop), plus `isomorphic_flop`/`cache_hit` (flop;
   `solve_flop(...).map(|x| x.0)` drops them). Also `rnr_p` when RNR is inactive, and the off-tree
   meta `pseudo_harmonic_facing`. **UI impact**: the "Certificado GTO IA", "Flop Isomórfico" and
   "Combos Subjuego" rows of the HU table and simulator advisor panels never render. Python reads
   them from the solver result; the app cannot rebuild them.
3. **Multiway fallback is a simplified port**. Python (`multiway_fallback` / `baseline_fallback`)
   does the following: it uses a HU range-conditioned equity, adds a +3% position bonus, and mixes
   strategies (`raise 0.65 / call 0.35`, `bet_75p / bet_33p / check`, pot-odds calling bands, 8%
   bluffs). It reports metadata `estimated_equity`, `num_opponents` and `iterations = equity_samples`.
   Rust (`equity_fallback`) plays one pure action (`call`/`fold`/`bet`/`check`) and reports
   `equity_estimate`. This changes AI and advisor play in every 3+ player pot of the 6-max/9-max
   simulator, so it is the most important parity gap found.
4. The study crate's `id` error message quotes `"abc"` instead of Python's `'abc'` (cosmetic).

## 6. Bugs fixed in `desktop/app`

| # | Where | Bug | Fix |
|---|---|---|---|
| 1 | `main.rs`, `api.rs` | Request bodies that were not valid JSON were passed to handlers as a JSON string, which then ran with defaults. `POST /v1/table/new` with `{bad` **started a hand** (200). Custom-table routes answered 404 `'session_id'` instead of 400. Python never runs a handler on an unparsable body | New `api::route_raw` (the WebView entry point). Empty body → `{}`. `/v1/decide/acpc` keeps plain-text matchstates. Every other known POST route answers invalid JSON or a non-object with **400** and the route's Python prefix (`Failed to start hand:`, `Invalid GameState:`, `JSON inválido:`, …) |
| 2 | `api.rs` decide/ACPC | Parse errors and router failures were both 400. ACPC ignored numeric strings (`"small_blind": "25"` silently used 50). A missing `matchstate` gave a vague parse error | Parse errors → 400. A router `InvalidInput` → 400 `Invalid GameState`. Internal failures → 500, as in `api.py`. `acpc_request` follows Python `float()`/`int()` and the `'matchstate'` KeyError |
| 3 | `api.rs::query_param` | Percent-decoded before turning `+` into a space, so `%2B` became a space (differs from `parse_qs`) | Replace `+` first, then decode. Unit test added |
| 4 | `api.rs::is_known_route` | `GET /v1/players/` and `/v1/custom-table/` (empty id) answered `Unknown route` | Routed to the handlers: 404 `Player modeler not available` / unknown session, as in Python |
| 5 | `heavy.rs` | `iterations`/`deals`/`seed`/`acting_player` were parsed as floats (`"2.5"` became 2 instead of an error). `seed + 100` could overflow in debug builds | `int_param` with Python `int()` semantics; `seed.wrapping_add(100)` |
| 6 | `ui/app.js` DB switch | After "Usar base de datos existente…" the backend reopens every service, but the UI kept the old session ids. The simulator sync poll then silently 404'd, actions failed with "unknown session", and the HU table kept counting the old session | `resetSessionsAfterDatabaseSwitch()` drops the HU and simulator sessions and timers. If the simulator was open, the same fresh live table is relaunched without touching the builder or a draft in it |
| 7 | `ui/app.js` folder batch | A double click on "Analizar carpeta" could read and queue the same images twice (the busy flag only covered the analysis phase) | `importState.folderBusy` guard plus a disabled button for the whole batch (still click-only) |
| 8 | `ui/app.js` labels | Rust tier ids rendered raw in the pills; the study journal printed the raw tier | Label aliases for `dcfr_flop_solver`, `dcfr_turn_solver`, `equity_fallback`; the journal uses `formatTier` |
| 9 | `ui/app.js` header | Kernel badge said "C++17 Activo" in the Rust app | "Kernel Rust" |
| 10 | `WIRING.md` | Listed `/v1/vision/status` as a Python route. The RNR wording for the HU table was ambiguous | Corrected; documents service construction, `route_raw`, and verification tools |

## 7. Tests (`cargo test -p poketext-desktop --release`: 22 passed)

E2E tests (`src/e2e_tests.rs`), each on its own temp SQLite file with the real services:

1. `e2e_hu_interactive_table_full_lifecycle_and_rnr_wiring`: plays HU hands (session reused) until
   both an AI postflop decision and a postflop advisor recommendation have been seen. Checks
   per step: stacks + pot = 200bb, board size matches street. Checks per hand: rake = min(5% of the
   called pot, 3bb), and only once a flop was dealt; human payout ∈ {0, net pot, ½ net pot}; no
   duplicate cards; AI cards shown only at showdown. Advisor recommendations must be legal, in
   range, finite and labelled. Also checks the RNR wiring above, exact main-router metric counts,
   `tier_counts` sum, all 26 response keys, the players/profile/pool persistence counts and the
   9 enriched node posteriors.
2. `e2e_custom_simulator_6max_full_lifecycle`: 6-max with human + `ai_rta` + 4 bots, 5% rake, ante
   and straddle. Checks forced bets (4.1bb) and all 46 session + 29 seat keys. Plays the hand with
   `step`/`action` and checks chip conservation and a strictly increasing `state_version`. Undo
   must restore actor, pot, street, board, bets, actions and every stack. Then: rake cap, 6 profiles
   with `table_format = "6max"`, immediate rebuy (+25bb), and `next-hand` (button rotation, hand-2
   chips computed with the auto-rebuy rule, one `rebuy` event per topped-up seat). Also covers
   add-player (waits for the next hand), remove-player (queued `leave_after_hand`) and the 404 error
   mapping.
3. `e2e_hand_history_import_and_study_journal`: PokerStars + 2 GGPoker hands (ante, straddle,
   all-in) with hero review, imported with the UI's paging loop (`limit` 2 → 2 pages; `offset`
   echo, `next_offset` → null, parse errors only on page 1, totals summed). Then re-import dedup, journal row/summary keys, verdict and frequency
   bounds, finite EV loss and strategies, labelled pure-GTO advisor. Also blank `source=`, a bad
   `limit`, a direct flop review, session isolation (Bug B) and delete/re-delete.
4. `e2e_solver_lab_flop_turn_river_rake_and_rnr`: river/turn/flop with rake, RNR and the
   `villain_action_bias` alias, IP and OOP acting. Checks all 21 keys, root actions = aggregate
   keys, the 13×13 grid (cells, best action ∈ roots, combo total = acting range) and GTO-comparison
   delta = hero EV(RNR) − EV(GTO). No comparison without a bias. 7 invalid inputs → 400.
5. `e2e_decide_all_streets_acpc_and_rnr_metadata`: preflop/flop/turn/river decisions with legal
   actions and amounts, RNR active vs a seeded calling station (`villain_id`, `rnr_p > 0`, reason)
   and exact metrics. ACPC: JSON, plain text with a newline, numeric strings, and the response
   action format. Error prefixes checked.
6. `e2e_arena_benchmark_ab_and_persistence`: 10 duplicate deals vs `calling_station`. Both arms
   (hero names, 20 hands, 5 estimators with ordered CIs, labelled tiers), the villain profile after
   the match, both runs persisted under their exact names, and failed runs not persisted.
7. `e2e_health_settings_db_switch_and_folder_listing_no_watch`: OPTIONS, health and vision
   status. Folder select validation and persistence (keeps the DB path). Listing is newest first,
   images only, not recursive, with `modified` in epoch seconds. Read returns the exact bytes and
   rejects traversal, subfolders, non-images and missing files. A late file triggers nothing on its
   own. DB switch: validation; a rejected switch keeps the services; a successful switch is
   persisted, keeps the folder and gives fresh services (old session 404, empty players).
8. `e2e_raw_body_transport_matches_python_semantics`: 16 raw-body cases (fix 1), no handler run on
   bad input, empty-id 404s.
9. `e2e_ui_contract_every_frontend_route_is_wired`: §3.
10. `e2e_ui_has_no_automatic_folder_analysis`: folder analysis is bound only to the button;
    `folder/read` is only called from the explicit batch; no timer near folder/vision code; no
    `watch(`.

Unit tests in `api.rs`/`heavy.rs`: `query_param_matches_python_parse_qs`, `acpc_request_decodes_like_api_py`
(new) plus the 9 existing route/solver/benchmark tests.

## 8. Commands run (from `desktop/`, Git Bash, `PATH=$HOME/.cargo/bin:$PATH`)

```
CARGO_TARGET_DIR=target-app cargo test -p poketext-desktop --release      # 22 passed, 0 failed (~0.55 s of test time)
repeated 10 + 5 more times                                               # 15/15 green
CARGO_TARGET_DIR=target-app cargo test -p poketext-desktop                # debug (overflow checks): 22 passed
CARGO_TARGET_DIR=target-app cargo clippy -p poketext-desktop --all-targets -- -D warnings            # 0 warnings
CARGO_TARGET_DIR=target-app cargo clippy -p poketext-desktop --release --all-targets -- -D warnings  # 0 warnings
node --check app/ui/app.js                                                # OK
CARGO_TARGET_DIR=target-app cargo build -p poketext-desktop --release --example api_bridge
python -I app/scripts/contract_diff.py .. target-app/release/examples/api_bridge.exe <out>   # statuses identical except /v1/vision/status
```

Caveat: `poketext-engine`, `poketext-study` and `poketext-vision` were being edited by other agents
during this track. These results reflect those crates as they were at the time of the final runs.
Re-run the commands above after their changes land.
