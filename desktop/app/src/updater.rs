//! Manual in-app updates from GitHub Releases.
//!
//! Nothing here runs on its own: `GET /v1/app/update-check` and `POST /v1/app/update-install`
//! are only called from explicit clicks in the UI (no startup check, no timer, no polling).

use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const GITHUB_OWNER: &str = "Luk4ConK";
pub const GITHUB_REPO: &str = "poketext";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/Luk4ConK/poketext/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Luk4ConK/poketext/releases";

const USER_AGENT: &str = concat!("Poketext-Desktop/", env!("CARGO_PKG_VERSION"));
const MAX_INSTALLER_BYTES: u64 = 150 * 1024 * 1024;
const MAX_RELEASE_JSON_BYTES: u64 = 4 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// Hosts GitHub redirects release downloads to.
const RELEASE_CDN_HOSTS: [&str; 2] = ["objects.githubusercontent.com", "release-assets.githubusercontent.com"];

type ApiError = (u16, String);

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

/// `v1.2.3-beta+build` -> `(1, 2, 3)`. Missing minor/patch count as 0; anything else is `None`.
fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let s = raw.trim();
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let core = s.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    let mut number = |required: bool| match parts.next() {
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse::<u64>().ok(),
        None if !required => Some(0),
        _ => None,
    };
    let version = (number(true)?, number(false)?, number(false)?);
    parts.next().is_none().then_some(version)
}

/// True only when both versions parse and `latest` has a higher `major.minor.patch`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    matches!((parse_version(current), parse_version(latest)), (Some(c), Some(l)) if l > c)
}

// ---------------------------------------------------------------------------
// Release metadata
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub no_releases_yet: bool,
    /// The check could not be completed (no network, rate limit...): the UI must not claim
    /// the app is up to date.
    pub check_failed: bool,
    /// Subset of `check_failed`: GitHub was not reachable at all.
    pub offline: bool,
    pub error_detail: Option<String>,
    pub release_name: Option<String>,
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
}

impl UpdateCheckResult {
    fn new(current_version: &str) -> Self {
        Self { current_version: current_version.to_owned(), ..Self::default() }
    }

    fn failed(current_version: &str, detail: String, offline: bool) -> Self {
        Self { check_failed: true, offline, error_detail: Some(detail), ..Self::new(current_version) }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "current_version": self.current_version,
            "latest_version": self.latest_version,
            "update_available": self.update_available,
            "no_releases_yet": self.no_releases_yet,
            "check_failed": self.check_failed,
            "offline": self.offline,
            "error_detail": self.error_detail,
            "release_name": self.release_name,
            "release_notes": self.release_notes,
            "published_at": self.published_at,
            "download_url": self.download_url,
            "asset_name": self.asset_name,
            "asset_size": self.asset_size,
            "releases_url": RELEASES_PAGE_URL,
        })
    }
}

/// Pick the Windows x64 NSIS installer (`*x64-setup.exe`), else any `*.exe`. Assets whose URL
/// would be refused by the installer route are never offered.
fn find_installer_asset(release: &Value) -> Option<(String, String, Option<u64>)> {
    let candidates: Vec<(String, String, Option<u64>)> = release
        .get("assets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?;
            let url = a.get("browser_download_url")?.as_str()?;
            (name.to_ascii_lowercase().ends_with(".exe") && validate_download_url(url).is_ok())
                .then(|| (name.to_owned(), url.to_owned(), a.get("size").and_then(Value::as_u64)))
        })
        .collect();
    candidates
        .iter()
        .find(|(name, _, _)| name.to_ascii_lowercase().ends_with("x64-setup.exe"))
        .or_else(|| candidates.first())
        .cloned()
}

/// Turn the JSON of GitHub's `releases/latest` into the UI contract. Pure: no I/O.
pub fn parse_release_response(current_version: &str, release_json: &Value) -> UpdateCheckResult {
    let text = |key: &str| {
        release_json.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let Some(tag) = text("tag_name").filter(|t| parse_version(t).is_some()) else {
        return UpdateCheckResult::failed(current_version, "La release de GitHub no tiene una versión reconocible.".into(), false);
    };
    let asset = find_installer_asset(release_json);
    UpdateCheckResult {
        update_available: is_newer_version(current_version, &tag),
        latest_version: Some(tag.trim_start_matches(['v', 'V']).to_owned()),
        release_name: text("name"),
        release_notes: text("body"),
        published_at: text("published_at"),
        download_url: asset.as_ref().map(|a| a.1.clone()),
        asset_name: asset.as_ref().map(|a| a.0.clone()),
        asset_size: asset.and_then(|a| a.2),
        ..UpdateCheckResult::new(current_version)
    }
}

enum ReleaseFetch {
    Release(Value),
    NotFound,
    Failed { detail: String, offline: bool },
}

fn fetch_latest_release() -> ReleaseFetch {
    // The test suite drives the real route table and must stay hermetic.
    if cfg!(test) {
        return ReleaseFetch::Failed { detail: "sin red (tests)".into(), offline: true };
    }
    let failed = |detail: String, offline| ReleaseFetch::Failed { detail, offline };
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).build();
    match agent.get(RELEASES_API_URL).set("User-Agent", USER_AGENT).set("Accept", "application/vnd.github+json").call() {
        Ok(resp) => match serde_json::from_reader(resp.into_reader().take(MAX_RELEASE_JSON_BYTES)) {
            Ok(v) => ReleaseFetch::Release(v),
            Err(e) => failed(format!("GitHub respondió algo que no se pudo leer: {e}"), false),
        },
        Err(ureq::Error::Status(404, _)) => ReleaseFetch::NotFound,
        Err(ureq::Error::Status(403 | 429, _)) => {
            failed("GitHub limitó las consultas desde esta conexión. Probá de nuevo más tarde.".into(), false)
        }
        Err(ureq::Error::Status(code, _)) => failed(format!("GitHub respondió HTTP {code}."), false),
        Err(ureq::Error::Transport(e)) => failed(format!("No se pudo conectar con GitHub: {e}"), true),
    }
}

fn check_result(current_version: &str, fetch: ReleaseFetch) -> UpdateCheckResult {
    match fetch {
        ReleaseFetch::Release(v) => parse_release_response(current_version, &v),
        ReleaseFetch::NotFound => UpdateCheckResult { no_releases_yet: true, ..UpdateCheckResult::new(current_version) },
        ReleaseFetch::Failed { detail, offline } => UpdateCheckResult::failed(current_version, detail, offline),
    }
}

/// `GET /v1/app/update-check`. Upstream problems are data (`check_failed`), not HTTP errors.
pub fn check_for_update() -> Result<Value, ApiError> {
    Ok(check_result(CURRENT_VERSION, fetch_latest_release()).to_value())
}

// ---------------------------------------------------------------------------
// Download URL policy
// ---------------------------------------------------------------------------

fn parse_https_url(raw: &str) -> Result<tauri::Url, String> {
    // Url::parse silently normalizes these (`\` -> `/`, dot segments, stripped whitespace);
    // no genuine release URL contains them, so refuse them before parsing.
    let lower = raw.to_ascii_lowercase();
    if raw.contains(['\\', ' ']) || raw.chars().any(char::is_control) || lower.contains("..") || lower.contains("%2e") {
        return Err("URL de descarga inválida.".into());
    }
    let url = tauri::Url::parse(raw).map_err(|e| format!("URL de descarga inválida: {e}"))?;
    if url.scheme() != "https" {
        return Err("La descarga debe usar https://.".into());
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return Err("La URL de descarga no puede llevar credenciales ni puerto.".into());
    }
    Ok(url)
}

/// A URL a client may ask to install: exactly
/// `https://github.com/Luk4ConK/poketext/releases/download/<tag>/<file>.exe`.
///
/// The release CDN hosts are deliberately NOT accepted here: they serve the assets of every
/// GitHub repository, so they are only trusted as redirect targets of a URL that passed this
/// check (see [`validate_redirect_url`]).
pub fn validate_download_url(url: &str) -> Result<(), String> {
    let url = parse_https_url(url)?;
    let segments: Vec<&str> = url.path_segments().map(Iterator::collect).unwrap_or_default();
    let from_repo = url.host_str() == Some("github.com")
        && matches!(segments.as_slice(), [owner, repo, "releases", "download", tag, file]
            if owner.eq_ignore_ascii_case(GITHUB_OWNER)
                && repo.eq_ignore_ascii_case(GITHUB_REPO)
                && !tag.is_empty()
                && file.len() > 4
                && file.to_ascii_lowercase().ends_with(".exe"));
    if from_repo {
        Ok(())
    } else {
        Err(format!("Solo se pueden instalar archivos .exe publicados en {RELEASES_PAGE_URL}."))
    }
}

/// A hop GitHub may redirect an accepted download to.
fn validate_redirect_url(url: &str) -> Result<(), String> {
    if validate_download_url(url).is_ok() {
        return Ok(());
    }
    match parse_https_url(url)?.host_str() {
        Some(host) if RELEASE_CDN_HOSTS.contains(&host) => Ok(()),
        _ => Err("GitHub redirigió la descarga a un servidor no permitido.".into()),
    }
}

// ---------------------------------------------------------------------------
// Download & launch
// ---------------------------------------------------------------------------

fn download_installer(url: &str, validate_redirect: impl Fn(&str) -> Result<(), String>) -> Result<Vec<u8>, ApiError> {
    // Redirects are followed by hand so that every hop goes through the host policy.
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let mut current = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let resp = agent.get(&current).set("User-Agent", USER_AGENT).call().map_err(|e| match e {
            ureq::Error::Status(code, _) => (502, format!("La descarga falló: GitHub respondió HTTP {code}.")),
            ureq::Error::Transport(t) => (502, format!("La descarga falló: {}", t.kind())),
        })?;
        if (300..400).contains(&resp.status()) {
            let next = resp.header("Location").unwrap_or_default().to_owned();
            validate_redirect(&next).map_err(|e| (502, e))?;
            current = next;
            continue;
        }
        let expected = resp.header("Content-Length").and_then(|s| s.parse::<u64>().ok());
        return read_installer(resp.into_reader(), expected);
    }
    Err((502, "La descarga falló: demasiadas redirecciones.".into()))
}

/// Read a whole installer, refusing oversized, truncated or non-Windows-executable data.
fn read_installer(reader: impl Read, expected_len: Option<u64>) -> Result<Vec<u8>, ApiError> {
    let too_big = || (502, format!("El instalador supera el máximo de {} MB.", MAX_INSTALLER_BYTES / 1024 / 1024));
    if expected_len.is_some_and(|n| n > MAX_INSTALLER_BYTES) {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    reader
        .take(MAX_INSTALLER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| (502, format!("La descarga se interrumpió: {e}")))?;
    if bytes.len() as u64 > MAX_INSTALLER_BYTES {
        return Err(too_big());
    }
    if expected_len.is_some_and(|n| n != bytes.len() as u64) {
        return Err((502, "La descarga llegó incompleta. Probá de nuevo.".into()));
    }
    if !bytes.starts_with(b"MZ") {
        return Err((502, "El archivo descargado no es un instalador de Windows.".into()));
    }
    Ok(bytes)
}

fn installer_path(dir: &Path, version: &str) -> PathBuf {
    let clean: String =
        version.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).take(32).collect();
    dir.join(format!("Poketext_update_{}.exe", if clean.is_empty() { "latest" } else { &clean }))
}

fn launch_installer(path: &Path, silent: bool) -> std::io::Result<()> {
    let mut cmd = Command::new(path);
    if silent {
        cmd.arg("/S");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: the installer outlives the app it replaces.
        cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    cmd.spawn().map(drop)
}

/// `POST /v1/app/update-install` with `{"download_url", "version", "silent": false}`.
/// Blocks until the installer is downloaded, starts it and returns without waiting for it.
pub fn download_and_launch_installer(body: &Value) -> Result<Value, ApiError> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }

    let url = body.get("download_url").and_then(Value::as_str).unwrap_or("").trim();
    if url.is_empty() {
        return Err((400, "Falta 'download_url'.".into()));
    }
    validate_download_url(url).map_err(|e| (400, e))?;
    let version = body.get("version").and_then(Value::as_str).unwrap_or("").trim();
    let silent = body.get("silent").and_then(Value::as_bool).unwrap_or(false);

    if BUSY.swap(true, Ordering::AcqRel) {
        return Err((409, "Ya hay una descarga de actualización en curso.".into()));
    }
    let _release = Release;

    let bytes = download_installer(url, validate_redirect_url)?;
    let path = installer_path(&std::env::temp_dir(), version);
    std::fs::write(&path, &bytes).map_err(|e| (500, format!("No se pudo guardar el instalador en {}: {e}", path.display())))?;
    launch_installer(&path, silent).map_err(|e| (500, format!("No se pudo abrir el instalador {}: {e}", path.display())))?;
    Ok(json!({"started": true, "installer_path": path.to_string_lossy(), "version": version}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_URL: &str = "https://github.com/Luk4ConK/poketext/releases/download/v1.2.0/Poketext_1.2.0_x64-setup.exe";

    fn release(tag: &str, assets: Value) -> Value {
        json!({"tag_name": tag, "name": "Poketext 1.2", "body": "- cambios\n", "published_at": "2026-12-24T10:00:00Z", "assets": assets})
    }

    #[test]
    fn constants_agree() {
        assert_eq!(RELEASES_PAGE_URL, format!("https://github.com/{GITHUB_OWNER}/{GITHUB_REPO}/releases"));
        assert_eq!(RELEASES_API_URL, format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest"));
        assert!(parse_version(CURRENT_VERSION).is_some());
    }

    #[test]
    fn version_comparison() {
        for (cur, new) in [("1.0.0", "v1.0.1"), ("1.9.0", "1.10.0"), ("v1.9.9", "2.0"), ("1.0.0", "V1.1.0-beta.1+77"), ("0.9", "1")] {
            assert!(is_newer_version(cur, new), "{cur} < {new}");
            assert!(!is_newer_version(new, cur), "{new} > {cur}");
        }
        for (cur, same) in [("1.0.0", "v1.0.0"), ("1.0", "1.0.0"), ("1.0.0", "1.0.0+build"), ("1.0.0", "1.0.0-rc1")] {
            assert!(!is_newer_version(cur, same) && !is_newer_version(same, cur), "{cur} == {same}");
        }
        for bad in ["", "v", "latest", "1..2", "1.2.x", "1.2.3.4", "-1.0.0", "99999999999999999999.0.0"] {
            assert!(!is_newer_version("1.0.0", bad), "{bad:?}");
            assert!(!is_newer_version(bad, "9.0.0"), "{bad:?}");
        }
    }

    #[test]
    fn release_parsing_prefers_the_x64_installer() {
        let base = "https://github.com/Luk4ConK/poketext/releases/download/v1.2.0";
        let r = parse_release_response("1.0.0", &release("v1.2.0", json!([
            {"name": "notes.txt", "browser_download_url": format!("{base}/notes.txt")},
            {"name": "tool.exe", "browser_download_url": format!("{base}/tool.exe"), "size": 1},
            {"name": "Poketext_1.2.0_x64-setup.exe", "browser_download_url": GOOD_URL, "size": 5_000_000},
        ])));
        assert!(r.update_available && !r.check_failed && !r.no_releases_yet);
        assert_eq!(r.latest_version.as_deref(), Some("1.2.0"));
        assert_eq!(r.download_url.as_deref(), Some(GOOD_URL));
        assert_eq!(r.asset_size, Some(5_000_000));
        assert_eq!(r.release_notes.as_deref(), Some("- cambios"));
        let v = r.to_value();
        assert_eq!(v["releases_url"], RELEASES_PAGE_URL);
        assert_eq!(v["published_at"], "2026-12-24T10:00:00Z");

        let only_tool = json!([{"name": "tool.exe", "browser_download_url": format!("{base}/tool.exe")}]);
        assert_eq!(parse_release_response("1.0.0", &release("v1.2.0", only_tool)).asset_name.as_deref(), Some("tool.exe"));
    }

    #[test]
    fn release_parsing_edge_cases() {
        assert!(!parse_release_response("1.2.0", &release("v1.2.0", json!([]))).update_available);
        // Newer release without a usable installer: still announced, nothing to download.
        let evil = json!([{"name": "x64-setup.exe", "browser_download_url": "https://evil.test/x64-setup.exe"}]);
        for assets in [json!([]), Value::Null, evil] {
            let r = parse_release_response("1.0.0", &release("v1.2.0", assets));
            assert!(r.update_available && r.download_url.is_none(), "{r:?}");
        }
        for bad in [json!({}), json!([]), json!({"tag_name": "nightly"})] {
            let r = parse_release_response("1.0.0", &bad);
            assert!(r.check_failed && !r.update_available, "{r:?}");
        }
    }

    #[test]
    fn missing_release_and_offline_are_distinct_from_up_to_date() {
        let none = check_result("1.0.0", ReleaseFetch::NotFound).to_value();
        assert_eq!((&none["no_releases_yet"], &none["check_failed"]), (&json!(true), &json!(false)));
        let off = check_for_update().expect("always 200").as_object().cloned().unwrap();
        assert_eq!((&off["offline"], &off["check_failed"], &off["update_available"]), (&json!(true), &json!(true), &json!(false)));
        assert_eq!(off["current_version"], CURRENT_VERSION);
    }

    #[test]
    fn download_url_policy() {
        validate_download_url(GOOD_URL).unwrap();
        for bad in [
            "",
            "not a url",
            "http://github.com/Luk4ConK/poketext/releases/download/v1/a.exe",
            "file:///C:/Windows/System32/calc.exe",
            "https://evil.test/Luk4ConK/poketext/releases/download/v1/a.exe",
            "https://github.com.evil.test/Luk4ConK/poketext/releases/download/v1/a.exe",
            "https://github.com@evil.test/Luk4ConK/poketext/releases/download/v1/a.exe",
            "https://user:pw@github.com/Luk4ConK/poketext/releases/download/v1/a.exe",
            "https://github.com:8443/Luk4ConK/poketext/releases/download/v1/a.exe",
            "https://github.com/evil/poketext/releases/download/v1/a.exe",
            "https://github.com/Luk4ConK/poketext/raw/main/a.exe",
            "https://github.com/Luk4ConK/poketext/releases/download/v1/a.zip",
            "https://github.com/Luk4ConK/poketext/releases/download/../../../../evil/x/releases/download/v1/a.exe",
            "https://github.com/Luk4ConK/poketext/releases/download/%2e%2e/%2E%2e/a.exe",
            "https://github.com/Luk4ConK/poketext/releases/download/v1\\..\\a.exe",
            // Shared CDN: only valid as a redirect target.
            "https://objects.githubusercontent.com/any/a.exe",
        ] {
            assert!(validate_download_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn redirect_policy() {
        for ok in [
            GOOD_URL,
            "https://objects.githubusercontent.com/github-production-release-asset/1/2?X-Amz-Signature=ab",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r&sig=a%2Bb",
        ] {
            validate_redirect_url(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for bad in ["", "/relative", "http://objects.githubusercontent.com/a", "https://evil.test/a", "https://objects.githubusercontent.com.evil.test/a"] {
            assert!(validate_redirect_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn installer_bytes_are_checked() {
        assert_eq!(read_installer(&b"MZ\x90\x00"[..], Some(4)).unwrap(), b"MZ\x90\x00");
        assert!(read_installer(&b"MZ"[..], None).is_ok());
        for (data, len) in [(&b""[..], None), (b"<html>", None), (b"MZ\x90", Some(10)), (b"MZ", Some(MAX_INSTALLER_BYTES + 1))] {
            assert_eq!(read_installer(data, len).unwrap_err().0, 502);
        }
        // Without a Content-Length the cap still applies.
        let endless = b"MZ".chain(std::io::repeat(0));
        assert!(read_installer(endless, None).unwrap_err().1.contains("150 MB"));
    }

    /// Local HTTP server answering each connection with the canned response of its path.
    fn serve(routes: Vec<(&'static str, String)>) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map(Result::unwrap);
                let path = lines.next().unwrap().split(' ').nth(1).unwrap().to_owned();
                lines.find(|l| l.is_empty());
                let reply = routes.iter().find(|(p, _)| *p == path).map_or("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n", |r| &r.1);
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        base
    }

    #[test]
    fn download_follows_only_validated_redirects() {
        let redirect = |to: &str| format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
        let file = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nMZdata".to_owned();
        let cdn = serve(vec![("/file", file)]);
        let origin = serve(vec![("/ok", redirect(&format!("{cdn}/file"))), ("/none", redirect(""))]);
        let allow_cdn = |u: &str| if u.starts_with(&cdn) { Ok(()) } else { Err("refused".to_owned()) };

        assert_eq!(download_installer(&format!("{origin}/ok"), allow_cdn).unwrap(), b"MZdata");
        // The real policy refuses the same hop (plain http, foreign host).
        assert!(download_installer(&format!("{origin}/ok"), validate_redirect_url).unwrap_err().1.contains("https"));
        assert_eq!(download_installer(&format!("{origin}/none"), allow_cdn).unwrap_err(), (502, "refused".into()));
        assert!(download_installer(&format!("{origin}/missing"), allow_cdn).unwrap_err().1.contains("404"));

        let looping = serve(vec![("/a", redirect("/a"))]);
        let target = format!("{looping}/a");
        let hops = std::cell::Cell::new(0);
        let looped = serve(vec![("/start", redirect(&target))]);
        let count = |_: &str| { hops.set(hops.get() + 1); if hops.get() > 1 { Err("second hop".to_owned()) } else { Ok(()) } };
        assert_eq!(download_installer(&format!("{looped}/start"), count).unwrap_err().1, "second hop");
    }

    #[test]
    fn installer_path_stays_in_the_temp_dir() {
        let dir = Path::new("T");
        assert_eq!(installer_path(dir, "1.2.0"), dir.join("Poketext_update_1.2.0.exe"));
        assert_eq!(installer_path(dir, ""), dir.join("Poketext_update_latest.exe"));
        for v in ["../../evil", "..\\evil", "C:\\x", "a/b:c*?"] {
            assert_eq!(installer_path(dir, v).parent(), Some(dir), "{v}");
        }
    }

    #[test]
    fn install_rejects_bad_requests_before_any_download() {
        for body in [json!({}), json!({"download_url": 5}), json!({"download_url": "http://github.com/x"}), json!({"download_url": "https://evil.test/a.exe"})] {
            assert_eq!(download_and_launch_installer(&body).unwrap_err().0, 400, "{body}");
        }
    }
}
