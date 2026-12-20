//! Vision backends:
//! 1. Claude Code CLI (`claude -p` headless subprocess; strips `ANTHROPIC_API_KEY` &
//!    `ANTHROPIC_AUTH_TOKEN` so it always uses the user's `claude.ai` login).
//! 2. Anthropic Messages API over HTTPS (`ureq` + `rustls`, no OpenSSL).
//!
//! Both implement [`VisionBackend`], which unit tests also implement to mock vision calls
//! with zero network or CLI invocations.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use serde_json::{json, Value};

use crate::draft::{
    is_truthy, pos_num, py_repr_str, value_to_py_str, CLAUDE_CODE_TIMEOUT_S, DEFAULT_BACKEND,
    DEFAULT_EFFORT, DEFAULT_MODEL, EXTRACTION_SCHEMA, MAX_IMAGE_BYTES, SUPPORTED_MEDIA_TYPES,
    SYSTEM_PROMPT,
};
use crate::{Result, ScreenshotReaderError};

const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const STRIPPED_ENV_VARS: [&str; 2] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

/// Structured input for a single vision read call.
#[derive(Debug, Clone)]
pub struct VisionReadRequest {
    pub image_bytes: Vec<u8>,
    pub media_type: String,
    pub user_text: String,
    pub system_prompt: String,
    pub schema: Value,
    pub model: String,
    pub effort: String,
}

/// Token usage metadata returned by Claude Code or the Anthropic API.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisionUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

impl VisionUsage {
    pub fn from_value(v: Option<&Value>) -> Self {
        let Some(obj) = v.and_then(Value::as_object) else {
            return Self::default();
        };
        Self {
            input_tokens: obj.get("input_tokens").and_then(Value::as_u64),
            output_tokens: obj.get("output_tokens").and_then(Value::as_u64),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "input_tokens": self.input_tokens,
            "output_tokens": self.output_tokens,
        })
    }
}

/// Structured output returned by a [`VisionBackend`].
#[derive(Debug, Clone)]
pub struct VisionReadOutput {
    pub extraction: Value,
    pub model: String,
    pub backend: String,
    pub usage: VisionUsage,
}

impl VisionReadOutput {
    pub fn to_value(&self) -> Value {
        json!({
            "extraction": self.extraction,
            "model": self.model,
            "backend": self.backend,
            "usage": self.usage.to_value(),
        })
    }
}

/// Abstraction over the Claude vision transport (`claude -p` CLI, Anthropic HTTPS API, or test mock).
pub trait VisionBackend: Send + Sync {
    /// Backend identifier (`"claude_code"` or `"api"`).
    fn kind(&self) -> &str;

    /// Run one vision extraction turn.
    fn read_table(&self, req: &VisionReadRequest) -> Result<VisionReadOutput>;
}

// --------------------------------------------------------------------------------------
// Executable lookup & backend resolution
// --------------------------------------------------------------------------------------

fn candidate_extensions(has_ext: bool) -> Vec<String> {
    if cfg!(windows) {
        let pathext = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        let mut exts = Vec::new();
        if has_ext {
            exts.push(String::new());
        }
        for ext in pathext.split(';').map(str::trim).filter(|e| !e.is_empty()) {
            let normalized = if ext.starts_with('.') {
                ext.to_string()
            } else {
                format!(".{ext}")
            };
            exts.push(normalized);
        }
        if !has_ext {
            exts.push(String::new());
        }
        exts
    } else {
        vec![String::new()]
    }
}

fn which_executable(name: &str) -> Option<String> {
    let p = Path::new(name);
    if p.is_file() {
        return Some(name.to_string());
    }
    let has_ext = p.extension().is_some();
    let exts = candidate_extensions(has_ext);
    if name.contains('/') || name.contains('\\') || p.is_absolute() {
        for ext in &exts {
            let cand = PathBuf::from(format!("{name}{ext}"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
        return None;
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for ext in &exts {
            let cand = dir.join(format!("{name}{ext}"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Path of the Claude Code CLI (`POKETEXT_CLAUDE_BIN` overrides the `PATH` lookup).
/// Port of `poketext.vision.screenshot_reader.claude_code_binary`.
pub fn claude_code_binary() -> Option<String> {
    if let Ok(override_bin) = std::env::var("POKETEXT_CLAUDE_BIN") {
        if !override_bin.is_empty() {
            if Path::new(&override_bin).exists() {
                return Some(override_bin);
            }
            return which_executable(&override_bin);
        }
    }
    which_executable("claude")
}

/// Resolve `"claude_code"` vs `"api"` backend from an explicit request or `POKETEXT_VISION_BACKEND`.
///
/// Mirrors `poketext.vision.screenshot_reader.resolve_backend`:
/// - `"claude_code" | "claude-code" | "cli" | "subscription"` -> `"claude_code"`
/// - `"api" | "sdk"` -> `"api"`
/// - When `has_client` is true (injected API/mock client), defaults to `"api"`.
/// - Otherwise (`"auto"`, default): `"claude_code"` when `claude` CLI is installed, else `"api"`.
pub fn resolve_backend(requested: Option<&str>, has_client: bool) -> &'static str {
    let env_val = std::env::var("POKETEXT_VISION_BACKEND").ok();
    let raw = requested
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env_val.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or(DEFAULT_BACKEND);
    let choice = raw.trim().to_ascii_lowercase();
    match choice.as_str() {
        "claude_code" | "claude-code" | "cli" | "subscription" => "claude_code",
        "api" | "sdk" => "api",
        _ if has_client => "api",
        _ => {
            if claude_code_binary().is_some() {
                "claude_code"
            } else {
                "api"
            }
        }
    }
}

/// Built-in HTTPS vision transport (`ureq` + `rustls`) is always compiled into the Rust binary.
/// Mirrors `poketext.vision.screenshot_reader.vision_sdk_available` for `/v1/health`.
pub fn vision_sdk_available() -> bool {
    true
}

/// Status dictionary for `/v1/health` (`{"backend": ..., "available": ...}`).
/// Mirrors `poketext.vision.screenshot_reader.vision_backend_status`.
pub fn vision_backend_status() -> Value {
    let backend = resolve_backend(None, false);
    let available = if backend == "claude_code" {
        claude_code_binary().is_some()
    } else {
        vision_sdk_available()
    };
    json!({
        "backend": backend,
        "available": available,
    })
}

// --------------------------------------------------------------------------------------
// Backend 1: Claude Code CLI (`claude -p`)
// --------------------------------------------------------------------------------------

/// Captured subprocess execution parameters and output (used by [`CommandRunner`]).
#[derive(Debug, Clone)]
pub struct SubprocessResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

/// Subprocess execution seam so `ClaudeCodeBackend` can be tested deterministically without
/// spawning an external process.
pub trait CommandRunner: Send + Sync {
    fn run(
        &self,
        program: &str,
        args: &[String],
        stdin_data: &str,
        cwd: &Path,
        env: &[(OsString, OsString)],
        timeout: Duration,
    ) -> Result<SubprocessResult>;
}

/// Production [`CommandRunner`] using `std::process::Command` with timeout and pipe readers.
#[derive(Debug, Default, Clone, Copy)]
pub struct StdCommandRunner;

impl CommandRunner for StdCommandRunner {
    fn run(
        &self,
        program: &str,
        args: &[String],
        stdin_data: &str,
        cwd: &Path,
        env: &[(OsString, OsString)],
        timeout: Duration,
    ) -> Result<SubprocessResult> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k.as_os_str(), v.as_os_str())))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            ScreenshotReaderError::new(format!("No se pudo ejecutar Claude Code: {err}"), 503)
        })?;

        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(stdin_data.as_bytes());
        }

        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();

        let stdout_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut out) = stdout_pipe {
                let _ = out.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });

        let stderr_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut err) = stderr_pipe {
                let _ = err.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        });

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(ScreenshotReaderError::new(
                            "Claude Code tardó demasiado en leer la captura.",
                            504,
                        ));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    let _ = child.kill();
                    return Err(ScreenshotReaderError::new(
                        format!("No se pudo ejecutar Claude Code: {err}"),
                        503,
                    ));
                }
            }
        };

        let stdout = stdout_handle.join().unwrap_or_default();
        let stderr = stderr_handle.join().unwrap_or_default();
        Ok(SubprocessResult {
            stdout,
            stderr,
            exit_code: status.code().unwrap_or(-1),
        })
    }
}

pub(crate) fn map_claude_code_error(text: &str) -> ScreenshotReaderError {
    let low = text.to_lowercase();
    if [
        "/login",
        "not logged in",
        "log in",
        "authenticat",
        "oauth",
        "credential",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return ScreenshotReaderError::new(
            "Claude Code no tiene una sesión iniciada. Abrí una terminal, ejecutá `claude` y usá /login con tu cuenta de claude.ai.",
            503,
        );
    }
    if [
        "usage limit",
        "rate limit",
        "limit reached",
        "429",
        "overloaded",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return ScreenshotReaderError::new(
            "Se alcanzó el límite de uso de tu plan de Claude; probá de nuevo más tarde.",
            429,
        );
    }
    let snippet: String = text.chars().take(300).collect();
    ScreenshotReaderError::new(
        format!("Claude Code no pudo leer la captura: {snippet}"),
        502,
    )
}

/// Filter environment variables for the `claude -p` child process: strips `ANTHROPIC_API_KEY`
/// and `ANTHROPIC_AUTH_TOKEN` (case-insensitively on Windows) so Claude Code never bills API credits.
pub fn filtered_claude_code_env<I, K, V>(vars: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
    V: Into<OsString>,
{
    vars.into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .filter(|(k, _)| {
            let name = k.to_string_lossy();
            !STRIPPED_ENV_VARS
                .iter()
                .any(|blocked| name.eq_ignore_ascii_case(blocked))
        })
        .collect()
}

/// Headless Claude Code CLI backend (`claude -p`).
pub struct ClaudeCodeBackend {
    binary: Option<String>,
    timeout: Duration,
    runner: Arc<dyn CommandRunner>,
}

impl Default for ClaudeCodeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeCodeBackend {
    pub fn new() -> Self {
        Self {
            binary: None,
            timeout: Duration::from_secs(CLAUDE_CODE_TIMEOUT_S),
            runner: Arc::new(StdCommandRunner),
        }
    }

    pub fn with_runner(
        binary: Option<String>,
        timeout: Duration,
        runner: Arc<dyn CommandRunner>,
    ) -> Self {
        Self {
            binary,
            timeout,
            runner,
        }
    }

    pub fn build_cli_args(req: &VisionReadRequest) -> Vec<String> {
        let schema_compact =
            serde_json::to_string(&req.schema).expect("EXTRACTION_SCHEMA serializes");
        vec![
            "-p".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--tools".into(),
            String::new(),
            "--no-session-persistence".into(),
            "--strict-mcp-config".into(),
            "--model".into(),
            req.model.clone(),
            "--effort".into(),
            req.effort.clone(),
            "--system-prompt".into(),
            req.system_prompt.clone(),
            "--json-schema".into(),
            schema_compact,
        ]
    }

    pub fn build_stdin_message(req: &VisionReadRequest) -> String {
        let message = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [
                    {
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": req.media_type,
                            "data": BASE64_STANDARD.encode(&req.image_bytes),
                        }
                    },
                    {"type": "text", "text": req.user_text}
                ]
            }
        });
        format!("{}\n", serde_json::to_string(&message).expect("stdin message serializes"))
    }
}

impl VisionBackend for ClaudeCodeBackend {
    fn kind(&self) -> &str {
        "claude_code"
    }

    fn read_table(&self, req: &VisionReadRequest) -> Result<VisionReadOutput> {
        let exe = self
            .binary
            .clone()
            .or_else(claude_code_binary)
            .ok_or_else(|| {
                ScreenshotReaderError::new(
                    "No se encontró Claude Code (`claude`). Instalalo o definí POKETEXT_CLAUDE_BIN.",
                    503,
                )
            })?;

        let args = Self::build_cli_args(req);
        let stdin_data = Self::build_stdin_message(req);
        let env = filtered_claude_code_env(std::env::vars_os());
        let proc = self.runner.run(
            &exe,
            &args,
            &stdin_data,
            &std::env::temp_dir(),
            &env,
            self.timeout,
        )?;

        let mut result_event: Option<Value> = None;
        let mut model_used = req.model.clone();
        for raw_line in proc.stdout.lines() {
            let line = raw_line.trim();
            if !line.starts_with('{') {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if event.get("type").and_then(Value::as_str) == Some("system")
                && event.get("subtype").and_then(Value::as_str) == Some("init")
            {
                if let Some(m) = event
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    model_used = m.to_string();
                }
            } else if event.get("type").and_then(Value::as_str) == Some("result") {
                result_event = Some(event);
            }
        }

        let Some(result) = result_event else {
            let fallback = if !proc.stderr.trim().is_empty() {
                proc.stderr.trim().to_string()
            } else if !proc.stdout.trim().is_empty() {
                proc.stdout.trim().to_string()
            } else {
                format!("código de salida {}", proc.exit_code)
            };
            return Err(map_claude_code_error(&fallback));
        };

        if is_truthy(result.get("is_error"))
            || result.get("subtype").and_then(Value::as_str) != Some("success")
        {
            let msg = result
                .get("result")
                .filter(|v| is_truthy(Some(v)))
                .map(value_to_py_str)
                .or_else(|| {
                    result
                        .get("subtype")
                        .filter(|v| is_truthy(Some(v)))
                        .map(value_to_py_str)
                })
                .unwrap_or_else(|| "error desconocido".into());
            return Err(map_claude_code_error(&msg));
        }

        if result.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
            return Err(ScreenshotReaderError::new(
                "El modelo no procesó esta imagen.",
                422,
            ));
        }

        let extraction = match result.get("structured_output") {
            Some(v) if !v.is_null() => v.clone(),
            _ => {
                let raw_text = result.get("result").and_then(Value::as_str).unwrap_or("");
                serde_json::from_str::<Value>(raw_text).map_err(|_| {
                    ScreenshotReaderError::new("La respuesta del modelo no fue JSON válido.", 502)
                })?
            }
        };

        if !extraction.is_object() {
            return Err(ScreenshotReaderError::new(
                "La respuesta del modelo no tiene el formato esperado.",
                502,
            ));
        }

        let usage = VisionUsage::from_value(result.get("usage"));
        Ok(VisionReadOutput {
            extraction,
            model: model_used,
            backend: "claude_code".into(),
            usage,
        })
    }
}

/// Functional wrapper matching Python `read_with_claude_code`.
pub fn read_with_claude_code(
    image_bytes: &[u8],
    media_type: &str,
    user_text: &str,
    model: &str,
    effort: &str,
    binary: Option<String>,
    timeout_s: u64,
) -> Result<Value> {
    let backend = ClaudeCodeBackend::with_runner(
        binary,
        Duration::from_secs(timeout_s),
        Arc::new(StdCommandRunner),
    );
    let req = VisionReadRequest {
        image_bytes: image_bytes.to_vec(),
        media_type: media_type.to_string(),
        user_text: user_text.to_string(),
        system_prompt: SYSTEM_PROMPT.to_string(),
        schema: EXTRACTION_SCHEMA.clone(),
        model: model.to_string(),
        effort: effort.to_string(),
    };
    Ok(backend.read_table(&req)?.to_value())
}

// --------------------------------------------------------------------------------------
// Backend 2: Anthropic Messages API over HTTPS (`ureq` + `rustls`)
// --------------------------------------------------------------------------------------

/// Anthropic Messages API HTTPS backend using `ureq` with `rustls` (zero OpenSSL).
pub struct AnthropicApiBackend {
    api_key: Option<String>,
    auth_token: Option<String>,
    base_url: String,
    timeout: Duration,
}

impl Default for AnthropicApiBackend {
    fn default() -> Self {
        Self::from_env()
    }
}

impl AnthropicApiBackend {
    pub fn from_env() -> Self {
        let api_key = std::env::var("ANTHROPIC_API_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let auth_token = std::env::var("ANTHROPIC_AUTH_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty());
        let base_url = std::env::var("ANTHROPIC_BASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ANTHROPIC_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        Self {
            api_key,
            auth_token,
            base_url,
            timeout: Duration::from_secs(CLAUDE_CODE_TIMEOUT_S),
        }
    }

    pub fn new(api_key: impl Into<String>) -> Self {
        let key = api_key.into();
        Self {
            api_key: if key.trim().is_empty() { None } else { Some(key) },
            auth_token: None,
            base_url: DEFAULT_ANTHROPIC_BASE_URL.to_string(),
            timeout: Duration::from_secs(CLAUDE_CODE_TIMEOUT_S),
        }
    }

    /// Build the exact JSON body sent to `POST /v1/messages?beta=true`.
    pub fn build_request_body(req: &VisionReadRequest) -> Value {
        json!({
            "model": req.model,
            "max_tokens": 16000,
            "fallbacks": "default",
            "system": req.system_prompt,
            "output_config": {
                "effort": req.effort,
                "format": {
                    "type": "json_schema",
                    "schema": req.schema,
                }
            },
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": req.media_type,
                                "data": BASE64_STANDARD.encode(&req.image_bytes),
                            }
                        },
                        {
                            "type": "text",
                            "text": req.user_text,
                        }
                    ]
                }
            ]
        })
    }

    /// Map an HTTP error response from the Anthropic API to [`ScreenshotReaderError`]
    /// (port of `_map_api_error`).
    pub fn map_http_status_error(status: u16, response_body: &str) -> ScreenshotReaderError {
        let msg = serde_json::from_str::<Value>(response_body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| v.get("message").and_then(Value::as_str).map(str::to_string))
            })
            .unwrap_or_else(|| response_body.trim().to_string());

        match status {
            400 => ScreenshotReaderError::new(format!("La API rechazó la imagen: {msg}"), 400),
            401 => ScreenshotReaderError::new(
                "Sin credenciales válidas de Claude. Ejecutá `ant auth login` o definí ANTHROPIC_API_KEY y reiniciá el servidor.",
                503,
            ),
            403 => ScreenshotReaderError::new(
                format!("La cuenta de Claude no tiene permiso para este modelo: {msg}"),
                503,
            ),
            429 => ScreenshotReaderError::new(
                "Límite de uso de la API alcanzado; probá de nuevo en un minuto.",
                429,
            ),
            code => ScreenshotReaderError::new(
                format!("Error de la API de Claude ({code}): {msg}"),
                502,
            ),
        }
    }

    /// Parse a `200 OK` Messages API response JSON into [`VisionReadOutput`].
    pub fn parse_response_body(body: &Value, default_model: &str) -> Result<VisionReadOutput> {
        let stop_reason = body.get("stop_reason").and_then(Value::as_str).unwrap_or("");
        if stop_reason == "refusal" {
            return Err(ScreenshotReaderError::new(
                "El modelo no procesó esta imagen.",
                422,
            ));
        }
        if stop_reason == "max_tokens" {
            return Err(ScreenshotReaderError::new(
                "La respuesta quedó cortada; probá con otra captura.",
                502,
            ));
        }

        let text = body
            .get("content")
            .and_then(Value::as_array)
            .and_then(|blocks| {
                blocks.iter().find_map(|b| {
                    if b.get("type").and_then(Value::as_str) == Some("text") {
                        b.get("text").and_then(Value::as_str)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or("");

        let extraction: Value = serde_json::from_str(text).map_err(|_| {
            ScreenshotReaderError::new("La respuesta del modelo no fue JSON válido.", 502)
        })?;
        if !extraction.is_object() {
            return Err(ScreenshotReaderError::new(
                "La respuesta del modelo no tiene el formato esperado.",
                502,
            ));
        }

        let model = body
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(default_model)
            .to_string();
        let usage = VisionUsage::from_value(body.get("usage"));

        Ok(VisionReadOutput {
            extraction,
            model,
            backend: "api".into(),
            usage,
        })
    }
}

impl VisionBackend for AnthropicApiBackend {
    fn kind(&self) -> &str {
        "api"
    }

    fn read_table(&self, req: &VisionReadRequest) -> Result<VisionReadOutput> {
        let api_key = self.api_key.clone().or_else(|| {
            std::env::var("ANTHROPIC_API_KEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
        let auth_token = self.auth_token.clone().or_else(|| {
            std::env::var("ANTHROPIC_AUTH_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });

        if api_key.is_none() && auth_token.is_none() {
            return Err(ScreenshotReaderError::new(
                "No hay credenciales de Claude configuradas. Ejecutá `ant auth login` o definí ANTHROPIC_API_KEY y reiniciá el servidor.",
                503,
            ));
        }

        let agent = ureq::AgentBuilder::new()
            .timeout_read(self.timeout)
            .timeout_write(Duration::from_secs(60))
            .timeout_connect(Duration::from_secs(30))
            .build();

        let url = format!("{}/v1/messages?beta=true", self.base_url);
        let mut request = agent
            .post(&url)
            .set("anthropic-version", ANTHROPIC_VERSION)
            .set("anthropic-beta", ANTHROPIC_FALLBACK_BETA)
            .set("content-type", "application/json");

        if let Some(key) = api_key {
            request = request.set("x-api-key", &key);
        } else if let Some(token) = auth_token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }

        let payload = Self::build_request_body(req);
        let response = match request.send_json(payload) {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                return Err(Self::map_http_status_error(code, &text));
            }
            Err(ureq::Error::Transport(_)) => {
                return Err(ScreenshotReaderError::new(
                    "No se pudo conectar con la API de Claude. Revisá la conexión.",
                    502,
                ));
            }
        };

        let body: Value = response.into_json().map_err(|_| {
            ScreenshotReaderError::new("La respuesta del modelo no fue JSON válido.", 502)
        })?;
        Self::parse_response_body(&body, &req.model)
    }
}

// --------------------------------------------------------------------------------------
// ScreenshotReader orchestrator
// --------------------------------------------------------------------------------------

pub(crate) fn validate_media_type(media_type: &str) -> Result<String> {
    let normalized = media_type.trim().to_ascii_lowercase();
    if !SUPPORTED_MEDIA_TYPES.contains(&normalized.as_str()) {
        let shown = if normalized.is_empty() {
            "desconocido"
        } else {
            normalized.as_str()
        };
        return Err(ScreenshotReaderError::bad_request(format!(
            "Formato de imagen no soportado ({shown}). Usá PNG, JPEG, WEBP o GIF."
        )));
    }
    Ok(normalized)
}

pub(crate) fn validate_image_size(raw: &[u8]) -> Result<()> {
    if raw.is_empty() {
        return Err(ScreenshotReaderError::bad_request("La imagen está vacía."));
    }
    if raw.len() > MAX_IMAGE_BYTES {
        return Err(ScreenshotReaderError::new(
            format!(
                "La imagen pesa {:.1} MB; el máximo es {:.0} MB.",
                raw.len() as f64 / 1e6,
                MAX_IMAGE_BYTES as f64 / 1e6
            ),
            413,
        ));
    }
    Ok(())
}

pub(crate) fn build_user_prompt(hints: Option<&Value>) -> String {
    let mut hint_lines: Vec<String> = Vec::new();
    if let Some(obj) = hints.and_then(Value::as_object) {
        if pos_num(obj.get("big_blind")).is_some() {
            if let Some(v) = obj.get("big_blind") {
                hint_lines.push(format!(
                    "The user says the big blind is {} (screen units).",
                    value_to_py_str(v)
                ));
            }
        }
        if pos_num(obj.get("small_blind")).is_some() {
            if let Some(v) = obj.get("small_blind") {
                hint_lines.push(format!(
                    "The user says the small blind is {}.",
                    value_to_py_str(v)
                ));
            }
        }
        if is_truthy(obj.get("hero_name")) {
            if let Some(v) = obj.get("hero_name") {
                let name: String = value_to_py_str(v).chars().take(40).collect();
                hint_lines.push(format!(
                    "The hero's screen name is {}.",
                    py_repr_str(&name)
                ));
            }
        }
    }
    if hint_lines.is_empty() {
        "Digitize this table.".to_string()
    } else {
        format!("Digitize this table.\n{}", hint_lines.join("\n"))
    }
}

/// Reads one poker table screenshot with Claude and builds a Custom Simulator builder draft.
/// Port of `poketext.vision.screenshot_reader.ScreenshotReader`.
pub struct ScreenshotReader {
    pub backend: String,
    pub model: String,
    pub effort: String,
    transport: Arc<dyn VisionBackend>,
}

impl Default for ScreenshotReader {
    fn default() -> Self {
        Self::new(None, None, None)
    }
}

impl ScreenshotReader {
    /// Construct a reader resolving `backend`, `model`, and `effort` from arguments,
    /// `POKETEXT_VISION_*` env vars, or defaults.
    pub fn new(model: Option<&str>, effort: Option<&str>, backend: Option<&str>) -> Self {
        let resolved_backend = resolve_backend(backend, false).to_string();
        let transport: Arc<dyn VisionBackend> = if resolved_backend == "claude_code" {
            Arc::new(ClaudeCodeBackend::new())
        } else {
            Arc::new(AnthropicApiBackend::from_env())
        };
        Self {
            backend: resolved_backend,
            model: Self::resolve_model(model),
            effort: Self::resolve_effort(effort),
            transport,
        }
    }

    /// Construct a reader with an injected [`VisionBackend`] (for tests or custom transports).
    /// Mirrors `ScreenshotReader(client=...)` in Python: defaults `backend` to `"api"` unless
    /// overridden by `backend` or `transport.kind()`.
    pub fn with_backend(
        transport: Arc<dyn VisionBackend>,
        model: Option<&str>,
        effort: Option<&str>,
        backend: Option<&str>,
    ) -> Self {
        let resolved_backend = match backend {
            Some(b) => resolve_backend(Some(b), true).to_string(),
            None => {
                let kind = transport.kind();
                if kind.is_empty() {
                    resolve_backend(None, true).to_string()
                } else {
                    kind.to_string()
                }
            }
        };
        Self {
            backend: resolved_backend,
            model: Self::resolve_model(model),
            effort: Self::resolve_effort(effort),
            transport,
        }
    }

    fn resolve_model(model: Option<&str>) -> String {
        model
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                std::env::var("POKETEXT_VISION_MODEL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| DEFAULT_MODEL.to_string())
    }

    fn resolve_effort(effort: Option<&str>) -> String {
        effort
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                std::env::var("POKETEXT_VISION_EFFORT")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| DEFAULT_EFFORT.to_string())
    }

    /// Validate `media_type`, strip optional `data:...;base64,` prefix, base64-decode strictly,
    /// and enforce `1..=MAX_IMAGE_BYTES`.
    /// Port of `ScreenshotReader.decode_image`.
    pub fn decode_image(image_base64: &str, media_type: &str) -> Result<Vec<u8>> {
        validate_media_type(media_type)?;
        let data = match image_base64.strip_prefix("data:") {
            Some(_) => image_base64
                .split_once(',')
                .map(|(_, b64)| b64)
                .unwrap_or(""),
            None => image_base64,
        };
        let raw = BASE64_STANDARD.decode(data).map_err(|_| {
            ScreenshotReaderError::bad_request("La imagen no es base64 válido.")
        })?;
        validate_image_size(&raw)?;
        Ok(raw)
    }

    /// Perform the vision extraction step (`{"extraction", "model", "backend", "usage"}`).
    /// Port of `ScreenshotReader.read`.
    pub fn read(
        &self,
        image_bytes: &[u8],
        media_type: &str,
        hints: Option<&Value>,
    ) -> Result<Value> {
        let req = VisionReadRequest {
            image_bytes: image_bytes.to_vec(),
            media_type: media_type.to_string(),
            user_text: build_user_prompt(hints),
            system_prompt: SYSTEM_PROMPT.to_string(),
            schema: EXTRACTION_SCHEMA.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
        };
        let out = self.transport.read_table(&req)?;
        Ok(out.to_value())
    }

    /// Full pipeline from raw `image_bytes` + `media_type` + `hints` to the `/v1/vision/screenshot`
    /// response payload (`draft`, `warnings`, `uncertain_fields`, `notes`, `extraction`, `model`,
    /// `usage`, `backend`).
    pub fn digitize_bytes(
        &self,
        image_bytes: &[u8],
        media_type: &str,
        hints: Option<&Value>,
    ) -> Result<Value> {
        let normalized_media = validate_media_type(media_type)?;
        validate_image_size(image_bytes)?;
        let read_res = self.read(image_bytes, &normalized_media, hints)?;
        let mut out = crate::draft::build_builder_draft(&read_res["extraction"], hints)?;
        if let Some(obj) = out.as_object_mut() {
            obj.insert("extraction".into(), read_res["extraction"].clone());
            obj.insert("model".into(), read_res["model"].clone());
            obj.insert("usage".into(), read_res["usage"].clone());
            obj.insert(
                "backend".into(),
                read_res
                    .get("backend")
                    .cloned()
                    .unwrap_or_else(|| Value::String(self.backend.clone())),
            );
        }
        Ok(out)
    }

    /// Full pipeline from base64-encoded image string, matching Python `ScreenshotReader.digitize`.
    pub fn digitize(
        &self,
        image_base64: &str,
        media_type: &str,
        hints: Option<&Value>,
    ) -> Result<Value> {
        let normalized_media = validate_media_type(media_type)?;
        let raw = Self::decode_image(image_base64, &normalized_media)?;
        self.digitize_bytes(&raw, &normalized_media, hints)
    }
}
