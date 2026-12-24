//! Contract-diff bridge (developer tool, not shipped).
//!
//! Serves the desktop `/v1/*` route table (`src/api.rs` + `src/heavy.rs`, compiled verbatim)
//! over stdin/stdout so an external driver can replay the exact same request sequence against
//! the Python reference server and against the Rust port, then diff the JSON shapes.
//!
//! Usage: `cargo run -p poketext-desktop --release --example api_bridge -- <workdir>`
//! Protocol: one JSON object per stdin line `{"method","path","query","raw"}` where `raw` is the
//! exact request body text (as the WebView would send it); one JSON object per stdout line
//! `{"status","body"}`. Requests go through `api::route_raw`, the same entry point as `main.rs`.
#[allow(dead_code)]
#[path = "../src/api.rs"]
mod api;
#[allow(dead_code)]
#[path = "../src/heavy.rs"]
mod heavy;
#[allow(dead_code)]
#[path = "../src/quick_session.rs"]
mod quick_session;
#[allow(dead_code)]
#[path = "../src/updater.rs"]
mod updater;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

fn main() {
    let workdir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("poketext_api_bridge"));
    std::fs::create_dir_all(&workdir).expect("create bridge workdir");
    let db_path = workdir.join("bridge.db");
    let services: Arc<dyn api::Services> = Arc::new(api::NativeServices::open(&db_path));
    let state = api::AppState {
        services: Arc::new(RwLock::new(services)),
        settings_path: workdir.join("settings.json"),
        screenshot_folder: Arc::new(Mutex::new(None)),
        database_path: Arc::new(Mutex::new(db_path)),
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let req: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(out, "{}", serde_json::json!({"status": 0, "body": {"error": e.to_string()}}));
                continue;
            }
        };
        let method = req["method"].as_str().unwrap_or("GET");
        let path = req["path"].as_str().unwrap_or("/");
        let query = req["query"].as_str().unwrap_or("");
        let raw = req["raw"].as_str().unwrap_or("");
        let reply = api::route_raw(&state, method, path, query, raw.as_bytes());
        let _ = writeln!(out, "{}", serde_json::json!({"status": reply.status, "body": reply.body}));
        let _ = out.flush();
    }
}
