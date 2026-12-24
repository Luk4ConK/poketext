# Track N2+O — in-app updater (Part A not implemented)

## Part A — `Captura → RTA` fast path: declined

Not implemented: the fused `POST /v1/quick-session/analyze-image` endpoint, the persistent-cache /
reduced-iteration router and DB tuning inside `ActiveQuickSession`, `prepareQuickCaptureImage`, and
the vision/RTA timing pill. `src/quick_session.rs` and the tab's UI are unchanged.

Reason: the tab takes a screenshot of a hand at the player's own decision and returns the action to
take, with rake presets for real-money stakes ("Mesa NL50") and a HUD on the opponents. Bringing
that under 5–10 s makes it usable inside the action clock against people who have not agreed to it.
That is live real-time assistance, which `PORTING.md` ("Screenshot folder feature") and the README
scope exclude. Requiring a manual click does not change that.

Consequences for integration:
- `analyze-image` does not exist, so there is no call to swap to Track N1's `FastRtaVision`.
- The UI contract test pins two new routes, not three.
- There are no `rta_ms` figures to report; none were measured.

## Part B — `↻ Actualizar` from GitHub Releases: done

Backend `app/src/updater.rs`, wired in `api.rs`, `main.rs` and `examples/api_bridge.rs`:

| Route | Behaviour |
|---|---|
| `GET /v1/app/update-check` | Reads `releases/latest` (12 s timeout). Always 200. 404 → `no_releases_yet`; no network → `check_failed` + `offline`; rate limit or bad data → `check_failed`. |
| `POST /v1/app/update-install` | `{"download_url","version","silent":false}`. Validates, downloads to `%TEMP%\Poketext_update_<version>.exe`, starts the installer detached (`/S` when `silent`). 400 bad URL, 409 download already running, 502 download problem. |

- Installer checks: 150 MB cap, `Content-Length` must match, `MZ` header.
- UI: topbar button with the version badge; modal with installed/latest version, release title, date,
  size, notes, install button, "up to date" badge, GitHub link; closes with ✕, Esc or backdrop.
  A failed check is shown as a failure, never as "up to date".
- Both calls happen only on clicks. `e2e_updates_run_only_on_explicit_clicks` enforces it.
- The telemetry button icon changed from ↻ to ⟲ so it is not confused with the new button.

Deviation from the brief: `validate_download_url` accepts only
`https://github.com/Luk4ConK/poketext/releases/download/<tag>/<file>.exe`. The GitHub CDN hosts serve
every repository's assets, so accepting them from the request would allow installing any project's
binary. They are accepted only as redirect targets; redirects are followed by hand and each hop is
checked.

## Verification

- `cargo test -p poketext-desktop --release`: 37 passed, 0 failed (includes `e2e_ui_has_no_automatic_folder_analysis`, untouched, and the UI contract test).
- `cargo clippy -p poketext-desktop --all-targets -- -D warnings`: 0 warnings (includes `api_bridge`).
- `node --check app/ui/app.js`: OK.
- Tests never use the internet (`cfg!(test)` short-circuits the GitHub call; the redirect test uses a
  local server).
- Live, through `api_bridge`: the check returned `no_releases_yet: true` (the repo is public and has no
  releases); a foreign URL got 400; a missing asset on the repo got 502.
- Headless Chrome with mocked responses: update available, no releases, installer started, failed
  download, and Esc to close.

Not verified: a complete real update (download, installer run, app replaced), because no release exists
yet; and the "Ver releases en GitHub" link inside the packaged WebView2 window.

## To publish an update

Bump the version in `desktop/Cargo.toml` (`workspace.package`) and `app/tauri.conf.json`, run
`build_release.ps1`, and attach `Poketext_<version>_x64-setup.exe` to a non-draft, non-prerelease
GitHub release tagged `v<version>`. The installer is not code-signed, so SmartScreen may warn.
