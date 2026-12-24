mod api;
#[cfg(test)]
mod e2e_tests;
mod heavy;
mod quick_session;
mod updater;

use api::{ApiResponse, AppState};
use std::{borrow::Cow, path::PathBuf};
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
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type")
        .body(body)
        .expect("valid response")
}

/// The UI is compiled into the binary, so it is served straight from memory without copying it.
fn static_response(path: &str) -> Response<Cow<'static, [u8]>> {
    let file = if path.is_empty() || path == "/" || path == "/index.html" {
        Some("index.html")
    } else {
        path.strip_prefix("/static/")
            .filter(|p| !p.contains("..") && !p.contains('/') && !p.contains('\\'))
    };
    let (mime, data) = match file {
        Some("index.html") => ("text/html; charset=utf-8", include_bytes!("../ui/index.html").as_slice()),
        Some("app.js") => ("application/javascript; charset=utf-8", include_bytes!("../ui/app.js").as_slice()),
        Some("styles.css") => ("text/css; charset=utf-8", include_bytes!("../ui/styles.css").as_slice()),
        _ => {
            return Response::builder()
                .status(404)
                .body(Cow::Borrowed(b"Not found".as_slice()))
                .unwrap()
        }
    };
    Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, mime)
        // The same URL carries different content after an app update: never reuse a stored copy.
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Cow::Borrowed(data))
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
            // This callback runs on the UI thread. The request moves to the worker as it is, so
            // not even its body (several MB for a screenshot) is copied here.
            tauri::async_runtime::spawn_blocking(move || {
                let (method, uri) = (request.method(), request.uri());
                let decoded_path = percent_encoding::percent_decode_str(uri.path())
                    .decode_utf8_lossy()
                    .into_owned();
                let path = decoded_path.as_str();
                if path == "/" || path == "/index.html" || path.starts_with("/static/") {
                    responder.respond(static_response(path));
                    return;
                }
                if *method == Method::OPTIONS {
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
                let reply = api::route_raw(&state, method.as_str(), path, query, request.body());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_files_come_from_memory_with_type_and_cache_headers() {
        for (path, mime, content) in [
            ("/", "text/html; charset=utf-8", include_str!("../ui/index.html")),
            ("/index.html", "text/html; charset=utf-8", include_str!("../ui/index.html")),
            ("/static/app.js", "application/javascript; charset=utf-8", include_str!("../ui/app.js")),
            ("/static/styles.css", "text/css; charset=utf-8", include_str!("../ui/styles.css")),
        ] {
            let r = static_response(path);
            assert_eq!((r.status().as_u16(), &r.headers()[header::CONTENT_TYPE]), (200, &header::HeaderValue::from_static(mime)));
            assert_eq!(r.headers()[header::CACHE_CONTROL], "no-cache");
            assert!(matches!(r.body(), Cow::Borrowed(b) if *b == content.as_bytes()), "{path}");
        }
        for path in ["/static/", "/static/nope.js", "/static/../app.js", "/static/a/app.js", "/other"] {
            assert_eq!(static_response(path).status(), 404, "{path}");
        }
        let api = json_response(ApiResponse { status: 200, body: serde_json::json!({"a": 1}) });
        assert_eq!(api.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(api.body(), br#"{"a":1}"#);
    }
}
