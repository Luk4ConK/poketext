//! In-process HTTP-shaped route table used by the custom WebView protocol.
use poketext_core::{schema::GameState, Decider, HandStore, OpponentModel, PoketextError};
use poketext_study::history::importer::import_hand_histories;
use poketext_study::study::service::{error_body, StudyService};
use poketext_tables::{table_session::InteractiveTableManager, CustomTableManager};
use poketext_engine::{acpc, router::HybridDecisionRouter};
use poketext_storage::{OpponentModeler, PoketextDb};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct AppState {
    pub services: Arc<std::sync::RwLock<Arc<dyn Services>>>,
    pub settings_path: PathBuf,
    pub screenshot_folder: Arc<Mutex<Option<PathBuf>>>,
    pub database_path: Arc<Mutex<PathBuf>>,
}

impl AppState {
    pub fn new(settings_path: PathBuf) -> Self {
        let settings = std::fs::read_to_string(&settings_path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .unwrap_or(Value::Null);
        let saved = settings
            .get("screenshot_folder")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let default_db = settings_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("poketext.db");
        let db = settings
            .get("database_path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or(default_db);
        Self {
            services: Arc::new(std::sync::RwLock::new(Arc::new(NativeServices::open(&db)))),
            settings_path,
            screenshot_folder: Arc::new(Mutex::new(saved)),
            database_path: Arc::new(Mutex::new(db)),
        }
    }
}

/// Service boundary for the parallel Rust crates. Keep route semantics here and
/// implement handlers in a service adapter once their public APIs are ready.
pub trait Services: Send + Sync {
    fn dispatch(&self, method: &str, path: &str, query: &str, body: Value) -> Option<(u16, Value)>;
    fn health(&self) -> Value;
}

pub(crate) struct NativeServices {
    pub(crate) db: Option<Arc<PoketextDb>>,
    pub(crate) model: Option<Arc<OpponentModeler>>,
    pub(crate) router: Arc<HybridDecisionRouter>,
    #[cfg(test)]
    pub(crate) advisor_router: Arc<HybridDecisionRouter>,
    table_manager: InteractiveTableManager,
    custom_manager: CustomTableManager,
    study: StudyService,
    quick_session: crate::quick_session::QuickSessionManager,
}
impl NativeServices {
    pub(crate) fn open(path: &Path) -> Self {
        let db = PoketextDb::open(path).ok().map(Arc::new);
        Self::from_db(db)
    }

    fn from_db(db: Option<Arc<PoketextDb>>) -> Self {
        let model = db.clone().map(OpponentModeler::new).map(Arc::new);
        let dyn_model = model.clone().map(|m| m as Arc<dyn OpponentModel>);
        // Main router: adaptive RNR enabled by default (matches cli.py::_cmd_serve).
        let mut router = HybridDecisionRouter::new();
        router.opponent_modeler = dyn_model.clone();
        router.enable_rnr = true;
        router.enable_depth_limited_postflop = true;
        let router = Arc::new(router);
        // Advisor: same solvers config, pure GTO (no RNR), mixed sampling, seed 777 (api.py).
        let mut advisor = HybridDecisionRouter::with_config(
            Default::default(),
            Default::default(),
            "mixed",
            777,
            250,
        );
        advisor.opponent_modeler = dyn_model.clone();
        advisor.enable_rnr = false;
        advisor.enable_depth_limited_postflop = true;
        let advisor_router = Arc::new(advisor);
        let advisor: Arc<dyn Decider> = advisor_router.clone();
        let ai: Arc<dyn Decider> = router.clone();
        let store = db.clone().map(|d| d as Arc<dyn HandStore>);
        let table_manager = InteractiveTableManager::new(ai.clone(), Some(advisor.clone()), store.clone(), 2026);
        let custom_manager = CustomTableManager::new(ai.clone(), Some(advisor.clone()), dyn_model.clone(), store, 2026);
        let study = StudyService::with_decider(ai, Some(advisor), dyn_model, db.clone());
        Self {
            db,
            model,
            router,
            #[cfg(test)]
            advisor_router,
            table_manager,
            custom_manager,
            study,
            quick_session: crate::quick_session::QuickSessionManager::new(),
        }
    }
}

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// `vision_backend_status()`, remembered for a short while. Every call searches `PATH` for the
/// Claude Code binary (about 15 ms), and the header asks for `/v1/health` after each table action.
/// Only looked up on request: nothing refreshes it in the background.
fn vision_backend_status() -> Value {
    const MAX_AGE: Duration = Duration::from_secs(30);
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match &*last {
        Some((at, status)) if at.elapsed() < MAX_AGE => status.clone(),
        _ => {
            let status = poketext_vision::vision_backend_status();
            *last = Some((Instant::now(), status.clone()));
            status
        }
    }
}

/// One row of `GET /v1/players`: the roster fields of `get_profile`, without building the JSON of
/// the per-node posteriors and sizing tells that the roster does not show.
fn roster_row_from_profile(p: &poketext_storage::opponent::OpponentProfile) -> Value {
    json!({
        "player_id": p.player_id,
        "hands_played": p.hands_played,
        "dominant_archetype": p.dominant_archetype,
        "archetype_probs": p.archetype_probs.to_value(6),
        "hud_stats": p.hud_stats.to_value(6),
        "drift_alert": p.drift_alert,
        "session_net_bb": poketext_storage::db::py_round(p.session_net_bb, 4),
        "table_format": p.table_format.as_str(),
    })
}

fn roster_row(model: &OpponentModeler, player_id: &str) -> Value {
    match model.profile(player_id) {
        Ok(p) => roster_row_from_profile(&p),
        Err(_) => json!({
            "player_id": player_id, "hands_played": 0, "dominant_archetype": null, "archetype_probs": {},
            "hud_stats": {}, "drift_alert": null, "session_net_bb": 0.0, "table_format": "6max",
        }),
    }
}

fn vision_status_value() -> Value {
    let mut status = vision_backend_status();
    if let Some(obj) = status.as_object_mut() {
        obj.insert(
            "vision_sdk_available".into(),
            json!(poketext_vision::vision_sdk_available()),
        );
    }
    status
}

/// Python `float(x)` for a JSON value (numbers, numeric strings, booleans).
fn py_float(v: &Value) -> Result<f64, String> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| format!("invalid number {n}")),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("could not convert string to float: '{s}'")),
        Value::Bool(b) => Ok(*b as i64 as f64),
        other => Err(format!("float() argument must be a string or a real number, not {other}")),
    }
}

/// Python `int(x)` for a JSON value (integers, integral strings, truncated floats, booleans).
fn py_int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|x| x.is_finite()).map(|x| x.trunc() as i64))
            .ok_or_else(|| format!("invalid integer {n}")),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("invalid literal for int() with base 10: '{s}'")),
        Value::Bool(b) => Ok(*b as i64),
        other => Err(format!("int() argument must be a string or a real number, not {other}")),
    }
}

/// `api.py` ACPC request decoding: a plain-text matchstate line uses the default blinds/stack/
/// budget; a JSON object must carry `matchstate` and may override the numeric parameters.
fn acpc_request(body: &Value) -> Result<(String, f64, f64, f64, i64), String> {
    if let Value::String(line) = body {
        return Ok((line.trim().to_owned(), 50.0, 100.0, 20_000.0, 5000));
    }
    let line = match body.get("matchstate") {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(other) => other.to_string(),
        None => return Err("'matchstate'".into()),
    };
    let f = |k: &str, d: f64| body.get(k).filter(|v| !v.is_null()).map_or(Ok(d), py_float);
    let budget = body
        .get("time_budget_ms")
        .filter(|v| !v.is_null())
        .map_or(Ok(5000), py_int)?;
    Ok((line, f("small_blind", 50.0)?, f("big_blind", 100.0)?, f("starting_stack", 20_000.0)?, budget))
}

/// A router failure on a state that parsed: invalid client data (bad cards, impossible spot)
/// stays a 400 "Invalid GameState"; an internal solver failure is a 500 like api.py.
fn decide_err(e: &PoketextError) -> (u16, Value) {
    match e {
        PoketextError::InvalidInput(_) => (400, json!({"error": format!("Invalid GameState: {e}")})),
        _ => (e.http_status(), json!({"error": e.to_string()})),
    }
}

fn core_err(e: &PoketextError) -> (u16, Value) {
    (e.http_status(), json!({"error": e.to_string()}))
}
impl Services for NativeServices {
    fn dispatch(&self, method: &str, path: &str, query: &str, body: Value) -> Option<(u16, Value)> {
        let result = match (method, path) {
            ("GET", "/v1/metrics") => {
                let mut metrics = self.router.metrics();
                if let Some(o) = metrics.as_object_mut() {
                    o.insert(
                        "flop_cache_hits".into(),
                        json!(*self.router.postflop_solver.cache_hits.lock()),
                    );
                    o.insert(
                        "flop_cache_misses".into(),
                        json!(*self.router.postflop_solver.cache_misses.lock()),
                    );
                    o.insert("native_cpp_available".into(), json!(true));
                }
                Some(metrics)
            }
            ("GET", "/v1/vision/status") => Some(vision_status_value()),
            ("GET", "/v1/players") => {
                let (Some(db), Some(model)) = (self.db.as_ref(), self.model.as_ref()) else {
                    return Some((200, json!({"players": []})));
                };
                let enriched = match model.bulk_player_profiles() {
                    Ok(profiles) => profiles.iter().map(roster_row_from_profile).collect::<Vec<_>>(),
                    Err(_) => db
                        .list_players()
                        .unwrap_or_else(|_| json!([]))
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|row| roster_row(model, row.get("player_id").and_then(Value::as_str).unwrap_or("")))
                        .collect::<Vec<_>>(),
                };
                Some(json!({"players": enriched}))
            }
            ("GET", "/v1/pool") => {
                let Some(db) = self.db.as_ref() else {
                    return Some((200, json!({"pool_priors": {}, "recent_hands": []})));
                };
                let priors = db.get_pool_priors().unwrap_or_else(|_| json!({}));
                let hands = db.get_recent_hands(25).unwrap_or_else(|_| json!([]));
                Some(json!({"pool_priors": priors, "recent_hands": hands}))
            }
            ("GET", "/v1/benchmarks") => {
                let Some(db) = self.db.as_ref() else {
                    return Some((200, json!({"benchmarks": []})));
                };
                let benchmarks = db.list_benchmark_runs(30).unwrap_or_else(|_| json!([]));
                Some(json!({"benchmarks": benchmarks}))
            }
            ("GET", "/v1/study/reviews") => {
                let limit = query_param(query, "limit").filter(|s| !s.trim().is_empty());
                let source = query_param(query, "source").filter(|s| !s.is_empty());
                return Some(match self.study.list_reviews_query(limit.as_deref(), source.as_deref()) {
                    Ok(v) => (200, v),
                    Err(e) => (e.status, error_body(&e)),
                });
            }
            ("GET", "/v1/custom-table/presets") => Some(json!({"presets": self.custom_manager.list_presets()})),
            ("GET", "/v1/custom-table/sessions") => Some(json!({"sessions": self.custom_manager.list_sessions()})),
            ("GET", _) if path.starts_with("/v1/custom-table/") => {
                let sid = path.trim_start_matches("/v1/custom-table/").trim();
                return Some(match self.custom_manager.get_session(sid) { Ok(v) => (200, v), Err(e) => core_err(&e) });
            }
            ("GET", _) if path.starts_with("/v1/players/") => {
                let pid = path.trim_start_matches("/v1/players/").trim();
                let Some(model) = self.model.as_ref().filter(|_| !pid.is_empty()) else {
                    return Some((404, json!({"error": "Player modeler not available"})));
                };
                let mut data = model.get_profile(pid);
                if let Some(nodes) = data.get_mut("node_posteriors").and_then(Value::as_object_mut) {
                    for (nk, ndata) in nodes.iter_mut() {
                        if let (Ok(g), Some(nobj)) = (model.rnr_guidance(pid, nk, None), ndata.as_object_mut()) {
                            nobj.insert("rnr_p".into(), json!(round4(g.rnr_p)));
                            nobj.insert("rnr_reason".into(), json!(g.reason));
                            nobj.insert("confidence_gap".into(), json!(round4(g.confidence_gap)));
                        }
                    }
                }
                Some(data)
            }
            ("POST", "/v1/decide") => {
                let state = match GameState::from_value(&body) {
                    Ok(state) => state,
                    Err(error) => return Some((400, json!({"error": format!("Invalid GameState: {error}")}))),
                };
                return Some(match self.router.decide(&state) {
                    Ok(decision) => (200, decision.to_value()),
                    Err(error) => decide_err(&error),
                });
            }
            ("POST", "/v1/study/review") | ("POST", "/v1/study/reviews/delete") => {
                let payload = match body {
                    Value::Null => json!({}),
                    Value::Object(_) => body,
                    _ => return Some((400, json!({"error": "JSON inválido: JSON object expected"}))),
                };
                return Some(match self.study.handle_post(path, &payload) { Ok(v) => (200, v), Err(e) => (e.status, error_body(&e)) });
            }
            ("POST", "/v1/history/import") => {
                let payload = match body {
                    Value::Null => json!({}),
                    Value::Object(_) => body,
                    _ => return Some((400, json!({"error": "JSON inválido: JSON object expected"}))),
                };
                return Some(match import_hand_histories(&self.study, &payload) { Ok(v) => (200, v), Err(e) => (e.status, error_body(&e)) });
            }
            ("POST", "/v1/solve/spot") => {
                return Some(match crate::heavy::solve_spot(&body) { Ok(v) => (200, v), Err(e) => (400, json!({"error": format!("Solve failed: {e}")})) });
            }
            ("POST", "/v1/benchmarks/run") => {
                return Some(match crate::heavy::run_benchmark(&body, self.db.as_ref(), self.model.as_ref()) { Ok(v) => (200, v), Err(e) => (400, json!({"error": format!("Benchmark failed: {e}")})) });
            }
            ("POST", "/v1/table/new") => {
                let r = poketext_tables::table_session::StartHandOptions::from_payload(&body).and_then(|o| self.table_manager.start_hand(o));
                return Some(match r { Ok(v) => (200, v), Err(e) => (400, json!({"error": format!("Failed to start hand: {e}")})) });
            }
            ("POST", "/v1/table/action") => {
                return Some(match self.table_manager.apply_human_action_payload(&body) { Ok(v) => (200, v), Err(e) => (400, json!({"error": format!("Action rejected: {e}")})) });
            }
            ("POST", _) if path.starts_with("/v1/custom-table/") => {
                let route = path.trim_start_matches("/v1/custom-table/");
                return Some(match self.custom_manager.dispatch(route, &body) { Ok(v) => (200, v), Err(e) => core_err(&e) });
            }
            ("POST", "/v1/decide/acpc") => {
                let parsed = acpc_request(&body).and_then(|(text, sb, bb, stack, budget)| {
                    let state = acpc::parse_acpc_matchstate(&text, sb, bb, stack, budget).map_err(|e| e.to_string())?;
                    Ok((text, state))
                });
                let (text, state) = match parsed {
                    Ok(v) => v,
                    Err(error) => return Some((400, json!({"error": format!("Invalid ACPC input: {error}")}))),
                };
                return Some(match self.router.decide(&state) {
                    Ok(decision) => {
                        let line = acpc::format_acpc_response(&text, &state, &decision);
                        let mut value = decision.to_value();
                        if let Some(object) = value.as_object_mut() {
                            object.insert("acpc_response".into(), json!(line));
                        }
                        (200, value)
                    }
                    Err(error) => decide_err(&error),
                });
            }
            ("GET", "/v1/quick-session/status") => Some(self.quick_session.status()),
            ("POST", "/v1/quick-session/start") => {
                return Some(match self.quick_session.start(&body) {
                    Ok(v) => (200, v),
                    Err(e) => (e.status, error_body(&e)),
                });
            }
            ("POST", "/v1/quick-session/analyze-draft") => {
                return Some(match self.quick_session.analyze_draft(&body) {
                    Ok(v) => (200, v),
                    Err(e) => (e.status, error_body(&e)),
                });
            }
            ("POST", "/v1/quick-session/outcome") => {
                return Some(match self.quick_session.record_outcome(&body) {
                    Ok(v) => (200, v),
                    Err(e) => (e.status, error_body(&e)),
                });
            }
            ("POST", "/v1/quick-session/end") => Some(self.quick_session.end()),
            ("GET", "/v1/app/update-check") => {
                return Some(match crate::updater::check_for_update() {
                    Ok(v) => (200, v),
                    Err((status, e)) => (status, json!({"error": e})),
                });
            }
            ("POST", "/v1/app/update-install") => {
                return Some(match crate::updater::download_and_launch_installer(&body) {
                    Ok(v) => (200, v),
                    Err((status, e)) => (status, json!({"error": e})),
                });
            }
            ("POST", "/v1/vision/screenshot") => match poketext_vision::read_screenshot_payload(&body) {
                Ok(value) => return Some((200, value)), Err(error) => return Some((error.http_status(), json!({"error":error.to_string()}))),
            },
            _ => None,
        };
        let _ = query;
        result.map(|value| (200, value))
    }
    fn health(&self) -> Value {
        json!({"status":"ok","version":env!("CARGO_PKG_VERSION"),"sampling_mode":self.router.sampling_mode,"native_cpp_available":true,"rnr_enabled":self.router.enable_rnr,
            "depth_limited_postflop":self.router.enable_depth_limited_postflop,"external_backend":self.router.external_backend.name(),"external_backend_available":self.router.external_backend.is_available(),"db_connected":self.db.is_some(),
            "vision_sdk_available":poketext_vision::vision_sdk_available(),"vision":vision_backend_status(),"flop_cache_hits":*self.router.postflop_solver.cache_hits.lock(),"flop_cache_misses":*self.router.postflop_solver.cache_misses.lock()})
    }
}

/// `urllib.parse.parse_qs` semantics for one key: `+` means space and is replaced *before*
/// percent-decoding, so an encoded `%2B` stays a literal plus.
fn query_param(query: &str, key: &str) -> Option<String> {
    let raw = query.split('&').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name == key).then_some(value)
    })?;
    Some(
        percent_encoding::percent_decode_str(&raw.replace('+', " "))
            .decode_utf8_lossy()
            .into_owned(),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Value,
}

/// Error prefix `server/api.py` puts in front of a body that is not a JSON object, per route.
fn bad_body_prefix(path: &str) -> &'static str {
    match path {
        "/v1/decide" => "Invalid GameState: ",
        "/v1/decide/acpc" => "Invalid ACPC input: ",
        "/v1/table/new" => "Failed to start hand: ",
        "/v1/table/action" => "Action rejected: ",
        "/v1/solve/spot" => "Solve failed: ",
        "/v1/benchmarks/run" => "Benchmark failed: ",
        _ if path.starts_with("/v1/custom-table/") => "",
        _ => "JSON inválido: ",
    }
}

/// Transport entry point used by the WebView protocol: decode the raw request body the way
/// `server/api.py` does, then route it.
///
/// * empty body → `{}`;
/// * `/v1/decide/acpc` also takes a plain-text matchstate line (anything not starting with `{`);
/// * every other known `POST` route requires a JSON object: invalid JSON or another JSON type is
///   a 400 with the route's usual error prefix (Python never runs the handler with defaults).
pub fn route_raw(state: &AppState, method: &str, path: &str, query: &str, raw: &[u8]) -> ApiResponse {
    let method = method.to_ascii_uppercase();
    if method != "POST" || !(is_known_route("POST", path) || is_desktop_post_route(path)) {
        let body = serde_json::from_slice(raw).unwrap_or(Value::Null);
        return route(state, &method, path, query, body);
    }
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return route(state, &method, path, query, json!({}));
    }
    if path == "/v1/decide/acpc" && !trimmed.starts_with('{') {
        return route(state, &method, path, query, Value::String(trimmed.to_owned()));
    }
    let bad = |detail: String| ApiResponse {
        status: 400,
        body: json!({"error": format!("{}{detail}", bad_body_prefix(path))}),
    };
    match serde_json::from_str::<Value>(trimmed) {
        Ok(body @ Value::Object(_)) => route(state, &method, path, query, body),
        Ok(_) => bad("JSON object expected".into()),
        Err(e) => bad(e.to_string()),
    }
}

fn is_desktop_post_route(path: &str) -> bool {
    matches!(
        path,
        "/v1/vision/folder/select" | "/v1/vision/folder/read" | "/v1/settings/database"
    )
}

pub fn route(state: &AppState, method: &str, path: &str, query: &str, body: Value) -> ApiResponse {
    let method = method.to_ascii_uppercase();
    if method == "OPTIONS" {
        return ApiResponse {
            status: 204,
            body: Value::Null,
        };
    }
    if method == "GET" && path == "/v1/health" {
        return ApiResponse {
            status: 200,
            body: state
                .services
                .read()
                .map(|svc| svc.health())
                .unwrap_or_else(|_| json!({"status":"error"})),
        };
    }
    if method == "GET" && path == "/v1/vision/folder/list" {
        let folder = state.screenshot_folder.lock().ok().and_then(|f| f.clone());
        return match folder {
            Some(folder) => match poketext_vision::folder::list_images(&folder) {
                Ok(images) => ApiResponse {
                    status: 200,
                    body: json!({"folder":folder.to_string_lossy(), "images":images.iter().map(|image| json!({"name":image.name,"modified":image.modified_ms/1000})).collect::<Vec<_>>()}),
                },
                Err(e) => ApiResponse {
                    status: 400,
                    body: json!({"error":e.to_string()}),
                },
            },
            None => ApiResponse {
                status: 200,
                body: json!({"folder":null,"images":[]}),
            },
        };
    }
    if method == "POST" && path == "/v1/vision/folder/select" {
        let Some(folder) = body
            .get("folder")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return ApiResponse {
                status: 400,
                body: json!({"error":"Folder path required"}),
            };
        };
        let folder = PathBuf::from(folder);
        if !folder.is_dir() {
            return ApiResponse {
                status: 400,
                body: json!({"error":"Folder not found"}),
            };
        }
        let mut settings = serde_json::Map::new();
        settings.insert("screenshot_folder".into(), json!(folder));
        let db = state
            .database_path
            .lock()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        settings.insert("database_path".into(), json!(db));
        if let Some(parent) = state.settings_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(
            &state.settings_path,
            serde_json::to_vec_pretty(&Value::Object(settings)).unwrap_or_default(),
        ) {
            return ApiResponse {
                status: 500,
                body: json!({"error":error.to_string()}),
            };
        }
        if let Ok(mut selected) = state.screenshot_folder.lock() {
            *selected = Some(folder.clone());
        }
        return ApiResponse {
            status: 200,
            body: json!({"folder":folder.to_string_lossy()}),
        };
    }
    if method == "GET" && path == "/v1/settings/database" {
        let db = state
            .database_path
            .lock()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        return ApiResponse {
            status: 200,
            body: json!({"database_path":db}),
        };
    }
    if method == "POST" && path == "/v1/settings/database" {
        let Some(db) = body
            .get("path")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return ApiResponse {
                status: 400,
                body: json!({"error":"Database path required"}),
            };
        };
        let db = PathBuf::from(db);
        if !db.is_file() {
            return ApiResponse {
                status: 400,
                body: json!({"error":"Database file not found"}),
            };
        }
        let opened_db = match PoketextDb::open(&db) {
            Ok(opened) => Arc::new(opened),
            Err(error) => {
                return ApiResponse {
                    status: 400,
                    body: json!({"error":format!("Invalid SQLite database: {error}")}),
                };
            }
        };
        let settings = json!({"screenshot_folder":state.screenshot_folder.lock().ok().and_then(|p| p.clone()), "database_path":db});
        if let Some(parent) = state.settings_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::write(
            &state.settings_path,
            serde_json::to_vec_pretty(&settings).unwrap_or_default(),
        ) {
            return ApiResponse {
                status: 500,
                body: json!({"error":error.to_string()}),
            };
        }
        if let Ok(mut selected) = state.database_path.lock() {
            *selected = db.clone();
        }
        if let Ok(mut services) = state.services.write() {
            *services = Arc::new(NativeServices::from_db(Some(opened_db)));
        }
        return ApiResponse {
            status: 200,
            body: json!({"database_path":db.to_string_lossy()}),
        };
    }
    if method == "POST" && path == "/v1/vision/folder/read" {
        let name = body.get("name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty()
            || Path::new(name).file_name().and_then(|s| s.to_str()) != Some(name)
            || name.contains('/')
            || name.contains('\\')
        {
            return ApiResponse {
                status: 400,
                body: json!({"error":"Invalid file name"}),
            };
        }
        let folder = state.screenshot_folder.lock().ok().and_then(|f| f.clone());
        return match folder
            .and_then(|f| poketext_vision::folder::read_image_file(f.join(name)).ok())
        {
            Some((bytes, media_type)) => {
                use base64::Engine;
                ApiResponse {
                    status: 200,
                    body: json!({"name":name,"media_type":media_type,"image_base64":base64::engine::general_purpose::STANDARD.encode(bytes)}),
                }
            }
            None => ApiResponse {
                status: 404,
                body: json!({"error":"Screenshot not found"}),
            },
        };
    }
    if is_known_route(&method, path) {
        // Take the services out of the lock first: a database switch waits for every reader, and
        // while it waits it blocks new ones, so one long solve would stall all other requests.
        let services = state.services.read().ok().map(|services| Arc::clone(&services));
        if let Some((status, body)) = services.and_then(|svc| svc.dispatch(&method, path, query, body)) {
            return ApiResponse { status, body };
        }
        return ApiResponse {
            status: 501,
            body: json!({"error":format!("not yet ported: {path}")}),
        };
    }
    ApiResponse {
        status: 404,
        body: json!({"error":format!("Unknown route: {path}")}),
    }
}

fn is_known_route(method: &str, path: &str) -> bool {
    if method == "GET" {
        return matches!(
            path,
            "/v1/metrics"
                | "/v1/vision/status"
                | "/v1/players"
                | "/v1/pool"
                | "/v1/study/reviews"
                | "/v1/quick-session/status"
                | "/v1/app/update-check"
                | "/v1/benchmarks"
                | "/v1/custom-table/presets"
                | "/v1/custom-table/sessions"
        ) || path.starts_with("/v1/players/")
            // An empty player id / session id is a 404 from the handler itself, as in api.py.
            || path.starts_with("/v1/custom-table/");
    }
    if method != "POST" {
        return false;
    }
    matches!(
        path,
        "/v1/vision/screenshot"
            | "/v1/decide"
            | "/v1/decide/acpc"
            | "/v1/table/new"
            | "/v1/table/action"
            | "/v1/solve/spot"
            | "/v1/benchmarks/run"
            | "/v1/study/review"
            | "/v1/study/reviews/delete"
            | "/v1/quick-session/start"
            | "/v1/quick-session/analyze-draft"
            | "/v1/quick-session/outcome"
            | "/v1/quick-session/end"
            | "/v1/app/update-install"
            | "/v1/history/import"
            | "/v1/custom-table/create"
            | "/v1/custom-table/next-hand"
            | "/v1/custom-table/action"
            | "/v1/custom-table/step"
            | "/v1/custom-table/options"
            | "/v1/custom-table/live-patch"
            | "/v1/custom-table/undo"
            | "/v1/custom-table/cards"
            | "/v1/custom-table/showdown"
            | "/v1/custom-table/players/add"
            | "/v1/custom-table/players/remove"
            | "/v1/custom-table/players/sit-out"
            | "/v1/custom-table/players/rebuy"
            | "/v1/custom-table/players/swap"
            | "/v1/custom-table/players/update"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestServices;
    impl Services for TestServices {
        fn dispatch(&self, method: &str, path: &str, _: &str, _: Value) -> Option<(u16, Value)> {
            (method == "GET" && path == "/v1/metrics").then(|| (200, json!({"total_requests":3})))
        }
        fn health(&self) -> Value {
            json!({"status":"ok"})
        }
    }
    fn state() -> AppState {
        AppState {
            services: Arc::new(std::sync::RwLock::new(Arc::new(TestServices))),
            settings_path: PathBuf::new(),
            screenshot_folder: Arc::new(Mutex::new(None)),
            database_path: Arc::new(Mutex::new(PathBuf::new())),
        }
    }
    #[test]
    fn health_dispatches() {
        assert_eq!(
            route(&state(), "GET", "/v1/health", "", Value::Null),
            ApiResponse {
                status: 200,
                body: json!({"status":"ok"})
            }
        );
    }
    #[test]
    fn native_health_has_runtime_fields() {
        let state = native_state("health");
        let response = route(&state, "GET", "/v1/health", "", Value::Null);
        assert_eq!(response.status, 200);
        assert_eq!(response.body["status"], "ok");
        assert!(response.body.get("vision").is_some());
        assert_eq!(response.body["db_connected"], true);
    }
    fn native_state(tag: &str) -> AppState {
        let dir = std::env::temp_dir().join(format!("poketext_api_{tag}_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let services = NativeServices::open(&dir.join("t.db"));
        AppState {
            services: Arc::new(std::sync::RwLock::new(Arc::new(services))),
            settings_path: PathBuf::new(),
            screenshot_folder: Arc::new(Mutex::new(None)),
            database_path: Arc::new(Mutex::new(PathBuf::new())),
        }
    }
    #[test]
    fn native_custom_table_and_study_routes() {
        let state = native_state("custom");
        let presets = route(&state, "GET", "/v1/custom-table/presets", "", Value::Null);
        assert_eq!(presets.status, 200, "{:?}", presets.body);
        let created = route(&state, "POST", "/v1/custom-table/create", "", json!({"preset": "hu"}));
        assert_eq!(created.status, 200, "{:?}", created.body);
        let sid = created.body["session_id"].as_str().expect("session_id").to_string();
        let got = route(&state, "GET", &format!("/v1/custom-table/{sid}"), "", Value::Null);
        assert_eq!(got.status, 200);
        let missing = route(&state, "POST", "/v1/custom-table/undo", "", json!({"session_id": "nope"}));
        assert_eq!(missing.status, 404);
        let hu = route(&state, "POST", "/v1/table/new", "", json!({}));
        assert_eq!(hu.status, 200, "{:?}", hu.body);
        let reviews = route(&state, "GET", "/v1/study/reviews", "limit=5", Value::Null);
        assert_eq!(reviews.status, 200, "{:?}", reviews.body);
        let bad = route(&state, "POST", "/v1/history/import", "", json!({"text": ""}));
        assert_eq!(bad.status, 400, "{:?}", bad.body);
    }
    #[test]
    fn route_dispatches_to_service() {
        assert_eq!(
            route(&state(), "GET", "/v1/metrics", "", Value::Null),
            ApiResponse {
                status: 200,
                body: json!({"total_requests":3})
            }
        );
    }
    #[test]
    fn unavailable_known_route_is_501() {
        assert_eq!(
            route(&state(), "POST", "/v1/decide", "", json!({})).status,
            501
        );
        assert_eq!(
            route(&state(), "POST", "/v1/decide", "", json!({})).body,
            json!({"error":"not yet ported: /v1/decide"})
        );
    }
    #[test]
    fn unknown_route_is_404() {
        assert_eq!(
            route(&state(), "GET", "/v1/nope", "", Value::Null).status,
            404
        );
    }
    #[test]
    fn query_param_matches_python_parse_qs() {
        // `+` is a space, `%2B` a literal plus (the order of the two decodings matters).
        assert_eq!(query_param("limit=5&source=a%2Bb+c", "source").as_deref(), Some("a+b c"));
        assert_eq!(query_param("source=hand%5Fhistory", "source").as_deref(), Some("hand_history"));
        assert_eq!(query_param("source=", "source").as_deref(), Some(""));
        assert_eq!(query_param("limit=5", "source"), None);
    }

    #[test]
    fn acpc_request_decodes_like_api_py() {
        assert_eq!(acpc_request(&json!("MATCHSTATE:1:7::|AsKd\n")).unwrap(), ("MATCHSTATE:1:7::|AsKd".into(), 50.0, 100.0, 20_000.0, 5000));
        let custom = json!({"matchstate": " M ", "small_blind": "25", "big_blind": 50, "starting_stack": 1e4, "time_budget_ms": "750"});
        assert_eq!(acpc_request(&custom).unwrap(), ("M".into(), 25.0, 50.0, 10_000.0, 750));
        assert_eq!(acpc_request(&json!({})).unwrap_err(), "'matchstate'");
        assert!(acpc_request(&json!({"matchstate": "M", "time_budget_ms": "1.5"})).unwrap_err().starts_with("invalid literal for int()"));
    }

    #[test]
    fn route_table_recognizes_custom_routes() {
        assert!(is_known_route("POST", "/v1/custom-table/players/rebuy"));
        assert!(is_known_route("GET", "/v1/custom-table/abc"));
    }
}
