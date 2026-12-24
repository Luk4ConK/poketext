mod api;
#[cfg(test)]
mod e2e_tests;
mod heavy;
mod quick_session;
mod updater;

use api::{ApiResponse, AppState};
use std::path::PathBuf;
use tauri::{
    http::{header, Method, Response},
    Manager,
};

fn json_response(reply: ApiResponse) -> Response<Vec<u8>> {
    let body = if reply.status == 204 {
        Vec::new()
    } else {
        serde_json::to_vec(&reply.body).unwrap_or_else(|_| b"{}".to_vec())
    };
    Response::builder()
        .status(reply.status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type")
        .body(body)
        .expect("valid response")
}

fn static_response(path: &str) -> Response<Vec<u8>> {
    let file = if path.is_empty() || path == "/" || path == "/index.html" {
        Some("index.html")
    } else {
        path.strip_prefix("/static/")
            .filter(|p| !p.contains("..") && !p.contains('/') && !p.contains('\\'))
    };
    let Some(file) = file else {
        return Response::builder()
            .status(404)
            .body(b"Not found".to_vec())
            .unwrap();
    };
    let data = match file {
        "index.html" => include_bytes!("../ui/index.html").as_slice(),
        "app.js" => include_bytes!("../ui/app.js").as_slice(),
        "styles.css" => include_bytes!("../ui/styles.css").as_slice(),
        _ => {
            return Response::builder()
                .status(404)
                .body(b"Not found".to_vec())
                .unwrap()
        }
    };
    let mime = if file.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if file.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else {
        "text/css; charset=utf-8"
    };
    Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, mime)
        .body(data.to_vec())
        .unwrap()
}

fn main() {
    let mut app_data = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    app_data.push("Poketext");
    std::fs::create_dir_all(&app_data).expect("create Poketext app data directory");
    let state = AppState::new(app_data.join("settings.json"));
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .manage(state)
        .register_asynchronous_uri_scheme_protocol("poketext", |context, request, responder| {
            let state: AppState = context.app_handle().state::<AppState>().inner().clone();
            let method = request.method().clone();
            let uri = request.uri().clone();
            let bytes = request.body().to_vec();
            tauri::async_runtime::spawn_blocking(move || {
                let decoded_path = percent_encoding::percent_decode_str(uri.path())
                    .decode_utf8_lossy()
                    .into_owned();
                let path = decoded_path.as_str();
                if path == "/" || path == "/index.html" || path.starts_with("/static/") {
                    responder.respond(static_response(path));
                    return;
                }
                if method == Method::OPTIONS {
                    responder.respond(json_response(api::route(
                        &state,
                        "OPTIONS",
                        path,
                        "",
                        serde_json::Value::Null,
                    )));
                    return;
                }
                let query = uri.query().unwrap_or("");
                let reply = api::route_raw(&state, method.as_str(), path, query, &bytes);
                responder.respond(json_response(reply));
            });
        })
        .setup(|app| {
            let window = app.get_webview_window("main").expect("main window");
            window.set_title("Poketext")?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Poketext");
}
