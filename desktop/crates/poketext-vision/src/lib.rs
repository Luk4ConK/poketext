//! Post-session poker table screenshot digitizer (`poketext-vision`).
//!
//! Faithful Rust port of `src/poketext/vision/screenshot_reader.py` plus the explicit
//! post-session batch folder listing helpers in [`folder`] (per `desktop/PORTING.md`).
//!
//! # Python -> Rust Mapping
//!
//! | Python (`poketext.vision.screenshot_reader` / `server.api`) | Rust (`poketext_vision`) |
//! |---|---|
//! | `DEFAULT_MODEL`, `DEFAULT_EFFORT`, `DEFAULT_BACKEND` | [`DEFAULT_MODEL`], [`DEFAULT_EFFORT`], [`DEFAULT_BACKEND`] |
//! | `CLAUDE_CODE_TIMEOUT_S`, `MAX_IMAGE_BYTES`, `SUPPORTED_MEDIA_TYPES` | [`CLAUDE_CODE_TIMEOUT_S`], [`MAX_IMAGE_BYTES`], [`SUPPORTED_MEDIA_TYPES`] |
//! | `EXTRACTION_SCHEMA`, `SYSTEM_PROMPT` | [`EXTRACTION_SCHEMA`] / [`extraction_schema`], [`SYSTEM_PROMPT`] |
//! | `ScreenshotReaderError(message, status)` | [`ScreenshotReaderError`] (`.message`, `.status`, `.http_status()`, `Into<PoketextError>`) |
//! | `normalize_card(raw)` | [`normalize_card`] (`&str -> Option<String>`) & [`normalize_card_value`] (`&Value -> Option<String>`) |
//! | `build_builder_draft(extraction, hints)` | [`build_builder_draft`] (`(&Value, Option<&Value>) -> Result<Value>`) |
//! | `claude_code_binary()` | [`claude_code_binary`] (`() -> Option<String>`) |
//! | `resolve_backend(requested, has_client=...)` | [`resolve_backend`] (`(Option<&str>, bool) -> &'static str`) |
//! | `vision_sdk_available()` | [`vision_sdk_available`] (`() -> bool`) |
//! | `vision_backend_status()` | [`vision_backend_status`] (`() -> Value`) |
//! | `read_with_claude_code(...)` | [`ClaudeCodeBackend`] (`impl VisionBackend`) & [`read_with_claude_code`] |
//! | `client.beta.messages.create(...)` + `_map_api_error` | [`AnthropicApiBackend`] (`impl VisionBackend`, HTTPS via `ureq` + `rustls`, no OpenSSL) |
//! | `ScreenshotReader` (`.decode_image`, `.read`, `.digitize`) | [`ScreenshotReader`] (`::decode_image`, `.read`, `.digitize`, `.digitize_bytes`) |
//! | `POST /v1/vision/screenshot` (`server/api.py`) | [`read_screenshot`] (`(&[u8], &str, &Value) -> Result<Value>`) & [`read_screenshot_payload`] |
//! | *(Desktop-only)* Post-session folder batch helpers | [`folder::ImageEntry`], [`folder::list_images`], [`folder::read_image_file`] (pure, no watcher) |

pub mod backend;
pub mod draft;
pub mod folder;

use std::sync::Arc;

use poketext_core::PoketextError;
use serde_json::{Map, Value};
use thiserror::Error;

pub use backend::{
    claude_code_binary, filtered_claude_code_env, read_with_claude_code, resolve_backend,
    vision_backend_status, vision_sdk_available, AnthropicApiBackend, ClaudeCodeBackend,
    CommandRunner, ScreenshotReader, StdCommandRunner, SubprocessResult, VisionBackend,
    VisionReadOutput, VisionReadRequest, VisionUsage,
};
pub use draft::{
    build_builder_draft, extraction_schema, normalize_card, normalize_card_value,
    CLAUDE_CODE_TIMEOUT_S, DEFAULT_BACKEND, DEFAULT_EFFORT, DEFAULT_MODEL, EXTRACTION_SCHEMA,
    MAX_IMAGE_BYTES, SUPPORTED_MEDIA_TYPES, SYSTEM_PROMPT,
};

/// Error carrying an HTTP status code hint (`400`, `404`, `413`, `422`, `429`, `502`, `503`, `504`)
/// for the API layer. Port of `poketext.vision.screenshot_reader.ScreenshotReaderError`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct ScreenshotReaderError {
    pub message: String,
    pub status: u16,
}

impl ScreenshotReaderError {
    pub fn new(message: impl Into<String>, status: u16) -> Self {
        Self {
            message: message.into(),
            status,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(message, 400)
    }

    pub fn http_status(&self) -> u16 {
        self.status
    }
}

impl From<ScreenshotReaderError> for PoketextError {
    fn from(err: ScreenshotReaderError) -> Self {
        match err.status {
            404 => PoketextError::NotFound(err.message),
            400..=499 => PoketextError::InvalidInput(err.message),
            _ => PoketextError::Other(anyhow::anyhow!(err.message)),
        }
    }
}

/// Vision crate result alias defaulting to [`ScreenshotReaderError`].
pub type Result<T, E = ScreenshotReaderError> = std::result::Result<T, E>;

const HINT_KEYS: [&str; 6] = [
    "big_blind",
    "small_blind",
    "ante",
    "straddle",
    "stack_units",
    "hero_name",
];

fn parse_opts(opts: &Value) -> (Option<&str>, Option<&str>, Option<&str>, Value) {
    let Some(obj) = opts.as_object() else {
        return (None, None, None, Value::Object(Map::new()));
    };
    let model = obj.get("model").and_then(Value::as_str);
    let effort = obj.get("effort").and_then(Value::as_str);
    let backend = obj.get("backend").and_then(Value::as_str);

    let mut hints_map = obj
        .get("hints")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    for key in HINT_KEYS {
        if !hints_map.contains_key(key) {
            if let Some(val) = obj.get(key) {
                hints_map.insert(key.to_string(), val.clone());
            }
        }
    }

    (model, effort, backend, Value::Object(hints_map))
}

/// Primary crate entry point: digitize `image_bytes` (`media_type`) into the exact JSON payload
/// returned by `POST /v1/vision/screenshot` in `src/poketext/server/api.py`:
/// `{"draft", "warnings", "uncertain_fields", "notes", "extraction", "model", "usage", "backend"}`.
///
/// `opts` may be `{}` / `null`, a hints object (`{"big_blind": 0.5, ...}`), or a request/options
/// object (`{"hints": {...}, "model": "...", "effort": "...", "backend": "claude_code"|"api"}`).
pub fn read_screenshot(image_bytes: &[u8], media_type: &str, opts: &Value) -> Result<Value> {
    let (model, effort, backend, hints) = parse_opts(opts);
    let reader = ScreenshotReader::new(model, effort, backend);
    reader.digitize_bytes(image_bytes, media_type, Some(&hints))
}

/// Same as [`read_screenshot`], but uses an injected [`VisionBackend`] (for deterministic tests).
pub fn read_screenshot_with_backend(
    image_bytes: &[u8],
    media_type: &str,
    opts: &Value,
    transport: Arc<dyn VisionBackend>,
) -> Result<Value> {
    let (model, effort, backend, hints) = parse_opts(opts);
    let reader = ScreenshotReader::with_backend(transport, model, effort, backend);
    reader.digitize_bytes(image_bytes, media_type, Some(&hints))
}

/// Convenience helper accepting the raw JSON body of `POST /v1/vision/screenshot`
/// (`{"image_base64": "...", "media_type": "...", "hints": {...}}`).
pub fn read_screenshot_payload(payload: &Value) -> Result<Value> {
    let obj = payload.as_object().ok_or_else(|| {
        ScreenshotReaderError::bad_request("JSON inválido: JSON object expected")
    })?;
    let image_base64 = obj
        .get("image_base64")
        .and_then(Value::as_str)
        .unwrap_or("");
    let media_type = obj.get("media_type").and_then(Value::as_str).unwrap_or("");
    let (model, effort, backend, hints) = parse_opts(payload);
    let reader = ScreenshotReader::new(model, effort, backend);
    reader.digitize(image_base64, media_type, Some(&hints))
}
