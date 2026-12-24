# API wiring status

The route table is in `src/api.rs` (`route()` → `NativeServices::dispatch`). The heavy handlers
ported from `api.py::_handle_solve_spot` / `_handle_run_benchmark` live in `src/heavy.rs`.
The WebView custom scheme (`src/main.rs`) runs every request on `spawn_blocking` and enters through
`api::route_raw`, which decodes the raw body exactly like `server/api.py`: an empty body is `{}`,
`/v1/decide/acpc` also accepts a plain-text matchstate line, and on every other known `POST` route
invalid JSON or a non-object body is a 400 with the route's usual error prefix (the handler never
runs with default values).

## Service construction (parity with `cli.py serve` + `DecisionHTTPServer`)

- Main router: `HybridDecisionRouter::new()` (mixed sampling, seed 2026) with the opponent modeler,
  **`enable_rnr = true`**, depth-limited postflop on. Used by `/v1/decide*`, the AI seat of the HU
  table, the `ai_rta` seats of custom tables and the study replays.
- Advisor router: mixed sampling, seed 777, **`enable_rnr = false`** (pure GTO advice).
  Difference: Python shares the preflop/river/postflop solver objects (and flop cache) between both
  routers; the Rust routers own their solvers, so `/v1/health` cache counters only count the main
  router.
- `InteractiveTableManager` and the live `CustomTableManager`: seed 2026.
- `StudyService::with_decider`: its own private `CustomTableManager` (seed 4242), so study replays
  and hand-history imports never appear in `/v1/custom-table/sessions`.

## All Python routes are wired

| Route | Backed by |
|---|---|
| `GET /v1/health`, `/v1/metrics` | main router (`rnr_enabled: true`) + `poketext-vision` status |
| `GET /v1/players`, `/v1/players/<id>`, `/v1/pool`, `/v1/benchmarks` | `poketext-storage` (db + opponent modeler, with `table_format` & per-node `rnr_p`/`rnr_reason`/`confidence_gap` enrichment) |
| `GET /v1/study/reviews`, `POST /v1/study/review`, `/v1/study/reviews/delete`, `/v1/history/import` | `poketext-study` (`StudyService`, private custom-table manager seed 4242) |
| `POST /v1/decide`, `/v1/decide/acpc` | main `HybridDecisionRouter` (+ `acpc`); parse errors 400, solver failures 500 |
| `POST /v1/table/new`, `/v1/table/action` | `poketext-tables::InteractiveTableManager` (AI = main router with RNR, advisor = GTO router) |
| `GET /v1/custom-table/{presets,sessions,<id>}`, `POST /v1/custom-table/*` | `poketext-tables::CustomTableManager::dispatch` |
| `POST /v1/solve/spot` | `heavy::solve_spot` (river DCFR+, turn exact, flop exact 1,176 runouts) |
| `POST /v1/benchmarks/run` | `heavy::run_benchmark` (GTO arm + adaptive RNR arm persisted to SQLite) |
| `POST /v1/vision/screenshot` | `poketext-vision` |

Desktop-only routes:
- `GET /v1/vision/status`: vision backend status (Python only exposes it inside `/v1/health`).
- `GET /v1/vision/folder/list`, `POST /v1/vision/folder/select`, `POST /v1/vision/folder/read`:
  explicit post-session folder batch (no watcher, no polling, analysis only on "Analizar carpeta").
- `GET /v1/app/update-check`, `POST /v1/app/update-install` (`src/updater.rs`): in-app update from
  GitHub Releases, only on the "↻ Actualizar" / "Descargar e instalar" clicks (no startup check, no
  timer). Upstream failures of the check are a 200 with `check_failed: true`.
- `GET/POST /v1/settings/database`: choose the SQLite file (default `%APPDATA%\Poketext\poketext.db`).
  Switching reopens every service on the new file; the UI drops the old table sessions.

`OPTIONS` → 204; unknown routes → 404 `Unknown route: <path>`; the 501 fallback is unused.

## Verification

- `src/e2e_tests.rs`: real-engine end-to-end tests over temporary SQLite files, including
  `e2e_ui_contract_every_frontend_route_is_wired` (scans `ui/app.js`, pins the 37 frontend calls
  and checks each reaches a handler) and `e2e_ui_has_no_automatic_folder_analysis`.
- `examples/api_bridge.rs`: serves this route table over stdin/stdout so a driver can replay the
  same requests against the Python server and diff the JSON shapes (see
  `../reports/track_f_app_e2e.md`).
