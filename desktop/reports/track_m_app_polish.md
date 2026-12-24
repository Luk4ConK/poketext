# Track M — Desktop App UI Polish, `Captura → RTA` Power Features & Telemetry Surfacing

## Summary
Polished the manual consecutive-capture `Captura → RTA` workflow in `desktop/app`, surfaced Wave 2/3 backend diagnostics (`table_format` badges and per-street postflop exploitability metrics) across existing desktop UI panels, and tightened quick-session rake propagation and session history tracking without introducing any background polling, timers, or automatic capture/folder analysis.

## Changes Made

### 1. `Captura → RTA` Consecutive-Session Tab (`desktop/app/src/quick_session.rs`, `desktop/app/ui/{index.html,styles.css,app.js}`)
- **Manual Clipboard Paste (`Ctrl+V`):**
  - Updated the dropzone hint to `"Arrastrá, elegí un archivo o pegá con Ctrl+V"` with a `<kbd>Ctrl+V</kbd>` badge.
  - Strictly manual `paste` listener active only on the `Captura → RTA` tab (supports both `clipboardData.items` and `clipboardData.files`), requires an active session before loading a pasted image into the preview box, and never triggers auto-analysis.
  - Scoped the Custom Table import drawer's `paste` listener to `state.activeTab === "custom"` so the two tabs never collide on `Ctrl+V`.
- **Session Rake Presets & Backend Propagation:**
  - Added quick rake preset pills (`Sin rake (0%)`, `Estándar (5% / 2bb)`, `Micro (5% / 3bb)`) synced with custom numeric inputs (`Rake %` and `Tope bb`) wired directly to `POST /v1/quick-session/start`.
  - Locked session start/rake controls while a session is running and surfaced the active rake summary pill in the toolbar.
  - Updated `quick_session.rs` so `ActiveQuickSession::new` immediately persists the session's `TableRecord` (with `rake_pct` / `rake_cap_bb`) in its isolated in-memory SQLite DB, injects session rake into drafts that omit explicit rake prior to `StudyService::replay_to_decision`, and returns structured `table`, `table_format`, `active_villain`, and `history` summaries in status/analyze responses.
- **High-Clarity RTA Decision Panel & Compact Session History:**
  - Upgraded the right-hand recommendation banner with Spanish primary actions (`RETIRARSE`, `PASAR`, `PAGAR`, `APOSTAR`, `SUBIR`, `ALL-IN`), sizing in BB and % of pot, exact recommendation frequency %, EV (when available), and solver tier / latency pills.
  - Added a 4-color mini-card context strip (`Hero`, `Board`, `Calle / Pos.`, `Pozo`, `Stack Ef.`, and `A pagar` when facing a bet; also fixed `spot.position` and `spot.effective_stack_bb` bindings).
  - Added an **Active Villain HUD Card** displaying villain ID, archetype pill, hands count, `VPIP / PFR / 3B`, `RNR p` (violet when active, neutral GTO otherwise), `table_format` badge (`HU` / `6-Max` / `Full Ring`), and `drift_alert` badge when present.
  - Added a proportional stacked strategy bar above detailed Spanish action distribution rows (exact `%` and `EV`, highlighting the recommended action).
  - Added a compact **Historial de la sesión** table showing the last 10 manually analyzed captures (`Mano #`, `Calle`, 4-color `Hero` & `Board`, colored `Acción RTA`) synced with backend `session.history` and cleared cleanly on **Finalizar sesión**.
- **Navigation Layout Polish (`desktop/app/ui/styles.css`):**
  - Updated `.tab-nav` from 5 columns to 7 columns on desktop (with responsive 4/3/2/1-column breakpoints) so all 7 top-level tabs align on a single balanced row.

### 2. Wave 2/3 Diagnostics Surfacing Across Existing Panels (`desktop/app/ui/{index.html,app.js}`)
- **`table_format` Badges (`HU` / `6-Max` / `Full Ring`):**
  - Added `TABLE_FORMAT_META` and `renderTableFormatBadge()` and surfaced format pills in:
    - **Inteligencia de Jugadores** roster rows (`/v1/players`) and player detail header (`/v1/players/{id}`),
    - **Simulador Custom (2–9J)** active rivals HUD sidebar (`/v1/custom-table/*` + `/v1/players`),
    - **Arena Benchmark A/B** post-match villain profile card,
    - **Captura → RTA** active villain HUD card and observed rivals list.
- **Per-Street Exploitability Telemetry (`avg_flop_exploitability_pct_pot`, `avg_turn_exploitability_pct_pot`, `avg_river_exploitability_pct_pot`):**
  - Added a compact `#badge-exploit` (`Exploit F/T/R`) pill in the global topbar telemetry strip that stays hidden until any postflop street metric is non-null, with a tooltip showing per-street and overall postflop exploitability.
  - Also surfaced `Exploit. Media (F / T / R)` in the Tab 1 **Estado RNR y Telemetría del Motor** card when non-null.

### 3. Policy Compliance & Testing (`desktop/app/src/e2e_tests.rs`)
- Zero folder watchers, zero background polling, zero `setInterval`/`setTimeout` auto-analysis loops, and zero automatic screenshot capture.
- Kept `e2e_ui_has_no_automatic_folder_analysis` and `e2e_ui_contract_every_frontend_route_is_wired` intact and passing.
- Extended `e2e_quick_capture_session_accumulates_consecutive_hands_and_resets_cleanly` to assert rake config propagation (`5%/2bb` and `0%/0bb`) to `status` and `table`, `active_villain` HUD fields, `history` accumulation (newest-first ordering & multi-street continuation), and clean reset to empty state on `/v1/quick-session/end`.

## Verification Results
- `node --check desktop/app/ui/app.js` — **PASS** (`JS syntax OK`)
- `cargo test -p poketext-desktop --release` — **PASS** (`23 passed; 0 failed; 0 ignored` in `7.46s`, including `e2e_ui_has_no_automatic_folder_analysis`, `e2e_ui_contract_every_frontend_route_is_wired`, and `e2e_quick_capture_session_accumulates_consecutive_hands_and_resets_cleanly`)
- `cargo clippy -p poketext-desktop --all-targets -- -D warnings` — **PASS** (`0 warnings`, including `examples/api_bridge.rs`)
