//! Local OpenAI-compatible bridge to the OpenCode CLI.
//!
//! The Freefall brain talks Chat Completions to this loopback server. Every
//! request is translated into an `opencode run` call for the selected
//! DeepSeek V4.1 Flash model, mirroring the originally installed Python
//! bridge while supporting both 1214 and 1214 Fast models from Rust.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::config::{which, OpenCodeConfig};

const MAX_BODY_BYTES: usize = 24_000_000;
const MAX_IMAGES: usize = 4;

#[derive(Debug, Clone)]
pub struct BridgeInfo {
    pub port: u16,
    pub token: String,
    pub base_url: String,
}

pub struct BridgeServer {
    info: BridgeInfo,
    calls: Arc<AtomicU64>,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct BridgeState {
    token: String,
    opencode_bin: PathBuf,
    agent: String,
    timeout: Duration,
    slot: Arc<tokio::sync::Semaphore>,
    calls: Arc<AtomicU64>,
}

impl BridgeServer {
    /// Start the bridge on `preferred_port` (falling back to an ephemeral
    /// loopback port when busy).
    pub fn start(preferred_port: u16, opencode: &OpenCodeConfig) -> Result<Self> {
        let opencode_bin = resolve_opencode_bin(opencode).ok_or_else(|| {
            anyhow!("OpenCode CLI not found. Install it or set `opencode.bin` / OPENCODE_BIN.")
        })?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let listener = bind_loopback(preferred_port)?;
        let port = listener.local_addr()?.port();
        let base_url = format!("http://127.0.0.1:{port}/v1");

        let calls = Arc::new(AtomicU64::new(0));
        let state = Arc::new(BridgeState {
            token: token.clone(),
            opencode_bin,
            agent: opencode.agent.clone(),
            timeout: Duration::from_secs(opencode.timeout_secs.max(10)),
            slot: Arc::new(tokio::sync::Semaphore::new(1)),
            calls: calls.clone(),
        });
        let app = Router::new()
            .route(
                "/health",
                get(|| async { json_response(StatusCode::OK, json!({"ok": true})) }),
            )
            .route(
                "/v1/health",
                get(|| async { json_response(StatusCode::OK, json!({"ok": true})) }),
            )
            .route("/v1/models", get(models_handler))
            .route("/v1/chat/completions", post(chat_handler))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .with_state(state);

        let (tx, rx) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("ff-opencode-bridge".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        eprintln!("bridge runtime error: {err}");
                        return;
                    }
                };
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(err) => {
                            eprintln!("bridge listener error: {err}");
                            return;
                        }
                    };
                    let _ = axum::serve(listener, app)
                        .with_graceful_shutdown(async move {
                            let _ = rx.await;
                        })
                        .await;
                });
            })
            .context("spawning bridge thread")?;

        let info = BridgeInfo {
            port,
            token,
            base_url,
        };
        // Wait until the listener is actually accepting requests.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if bridge_health(&info.base_url) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(anyhow!(
                    "OpenCode bridge did not become ready on port {port}"
                ));
            }
            std::thread::sleep(Duration::from_millis(40));
        }

        Ok(Self {
            info,
            calls,
            shutdown: Some(tx),
            thread: Some(thread),
        })
    }

    pub fn info(&self) -> &BridgeInfo {
        &self.info
    }

    /// Model requests sent since the start: each one uses the user's plan.
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    pub fn healthy(&self) -> bool {
        bridge_health(&self.info.base_url)
    }
}

impl Drop for BridgeServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn bind_loopback(preferred_port: u16) -> Result<TcpListener> {
    match TcpListener::bind(("127.0.0.1", preferred_port)) {
        Ok(listener) => {
            listener.set_nonblocking(true)?;
            Ok(listener)
        }
        Err(_) if preferred_port != 0 => {
            let listener = TcpListener::bind(("127.0.0.1", 0))
                .context("binding ephemeral port for OpenCode bridge")?;
            listener.set_nonblocking(true)?;
            Ok(listener)
        }
        Err(err) => Err(err).context("binding port for OpenCode bridge"),
    }
}

pub fn bridge_health(base_url: &str) -> bool {
    let root = base_url
        .trim_end_matches('/')
        .strip_suffix("/v1")
        .unwrap_or(base_url.trim_end_matches('/'));
    let url = format!("{root}/health");
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(900))
        .no_proxy()
        .build()
        .ok()
        .and_then(|c| c.get(&url).send().ok())
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

fn json_response(status: StatusCode, value: Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(value.to_string()))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    json_response(status, json!({"error": {"message": message.into()}}))
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    let expected = format!("Bearer {token}");
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == expected)
        .unwrap_or(false)
}

async fn models_handler(State(state): State<Arc<BridgeState>>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state.token) {
        return error_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let mut models: Vec<Value> = crate::model_presets::MODEL_PRESETS
        .iter()
        .filter(|preset| preset.provider.uses_bridge())
        .map(|preset| json!({"id": preset.bridge_model_id(), "object": "model"}))
        .collect();
    // Keep the legacy bare DeepSeek ids working for already-saved configs.
    for id in ["deepseek-v4.1-flash-fast", "deepseek-v4.1-flash"] {
        models.push(json!({"id": id, "object": "model"}));
    }
    json_response(StatusCode::OK, json!({"object": "list", "data": models}))
}

async fn chat_handler(
    State(state): State<Arc<BridgeState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorized(&headers, &state.token) {
        return error_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let request: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "Invalid JSON request"),
    };
    if !request.is_object() {
        return error_response(StatusCode::BAD_REQUEST, "Expected a JSON object");
    }
    let model = match request.get("model").and_then(Value::as_str) {
        Some(m) => match normalize_model(m) {
            Some(m) => m,
            None => return error_response(StatusCode::BAD_REQUEST, "Unsupported model"),
        },
        None => return error_response(StatusCode::BAD_REQUEST, "Model required"),
    };
    let stream = request
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let messages = match request.get("messages").and_then(Value::as_array) {
        Some(m) if !m.is_empty() => m.clone(),
        _ => return error_response(StatusCode::BAD_REQUEST, "Messages required"),
    };

    let permit = match state.slot.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error_response(StatusCode::TOO_MANY_REQUESTS, "OpenCode bridge busy"),
    };

    let temp = match TempDir::new() {
        Ok(t) => t,
        Err(err) => {
            drop(permit);
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Creating temp directory failed: {err:#}"),
            );
        }
    };
    let prepared = match prepare_conversation(&messages, temp.path()) {
        Ok(p) => p,
        Err(message) => {
            drop(permit);
            return error_response(StatusCode::BAD_REQUEST, message);
        }
    };

    let opencode_bin = state.opencode_bin.clone();
    let agent = state.agent.clone();
    let timeout = state.timeout;
    let temp_dir = temp.path().to_path_buf();
    let prompt = prepared.prompt;
    let files = prepared.files;
    let model_owned = model.clone();

    state.calls.fetch_add(1, Ordering::SeqCst);
    let gone = Arc::new(AtomicBool::new(false));
    let _caller = CallerGone(gone.clone());
    let result = tokio::task::spawn_blocking(move || {
        // Both last until OpenCode has ended, also when the caller is gone.
        let _slot = permit;
        let _temp = temp;
        run_opencode_completion(
            &opencode_bin,
            &agent,
            &model_owned,
            &prompt,
            &files,
            &temp_dir,
            timeout,
            &gone,
        )
    })
    .await;

    let answer = match result {
        Ok(Ok(answer)) if !answer.trim().is_empty() => answer,
        Ok(Ok(_)) => return error_response(StatusCode::BAD_GATEWAY, "OpenCode returned no text"),
        Ok(Err(err)) => {
            return error_response(StatusCode::BAD_GATEWAY, format!("OpenCode failed: {err}"))
        }
        Err(err) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("OpenCode task failed: {err}"),
            )
        }
    };

    let full_model = model.clone();
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
    let created = chrono::Utc::now().timestamp();
    if stream {
        let chunks = [
            json!({
                "id": id, "object": "chat.completion.chunk", "created": created, "model": full_model,
                "choices": [{"index": 0, "delta": {"role": "assistant", "content": answer}, "finish_reason": null}]
            }),
            json!({
                "id": id, "object": "chat.completion.chunk", "created": created, "model": full_model,
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
            }),
        ];
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(&chunk.to_string());
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(body))
            .unwrap_or_else(|_| Response::new(Body::empty()))
    } else {
        json_response(
            StatusCode::OK,
            json!({
                "id": id, "object": "chat.completion", "created": created, "model": full_model,
                "choices": [{"index": 0, "message": {"role": "assistant", "content": answer}, "finish_reason": "stop"}]
            }),
        )
    }
}

fn normalize_model(raw: &str) -> Option<String> {
    let preset = crate::model_presets::find_model_preset(raw)?;
    preset
        .provider
        .uses_bridge()
        .then(|| preset.bridge_model_id())
}

struct PreparedConversation {
    prompt: String,
    files: Vec<String>,
}

fn prepare_conversation(
    messages: &[Value],
    temp_dir: &Path,
) -> std::result::Result<PreparedConversation, String> {
    let mut parts: Vec<Value> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    for message in messages {
        let obj = message.as_object().ok_or("Invalid message")?;
        let role = obj
            .get("role")
            .and_then(Value::as_str)
            .ok_or("Invalid message role")?;
        if !matches!(role, "system" | "developer" | "user" | "assistant") {
            return Err("Unsupported role".into());
        }
        let empty = Value::String(String::new());
        let content = obj.get("content").unwrap_or(&empty);
        if let Some(text) = content.as_str() {
            parts.push(json!({"role": role, "content": text}));
            continue;
        }
        let content_parts = content.as_array().ok_or("Invalid content")?;
        let mut texts: Vec<String> = Vec::new();
        for part in content_parts {
            let part = part.as_object().ok_or("Invalid content part")?;
            match part.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = part
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or("Invalid text part")?;
                    texts.push(text.to_string());
                }
                Some("image_url") => {
                    let url = part
                        .get("image_url")
                        .and_then(Value::as_object)
                        .and_then(|o| o.get("url"))
                        .and_then(Value::as_str)
                        .ok_or("Invalid image_url part")?;
                    let (prefix, ext) =
                        if let Some(rest) = url.strip_prefix("data:image/png;base64,") {
                            (rest, "png")
                        } else if let Some(rest) = url.strip_prefix("data:image/jpeg;base64,") {
                            (rest, "jpg")
                        } else if let Some(rest) = url.strip_prefix("data:image/webp;base64,") {
                            (rest, "webp")
                        } else {
                            return Err("Only embedded images supported".into());
                        };
                    if files.len() >= MAX_IMAGES {
                        return Err("Too many images".into());
                    }
                    let raw = base64::engine::general_purpose::STANDARD
                        .decode(prefix)
                        .map_err(|_| "Invalid base64 image".to_string())?;
                    let path = temp_dir.join(format!("image-{}.{}", files.len(), ext));
                    std::fs::write(&path, raw).map_err(|e| format!("Writing image failed: {e}"))?;
                    files.push(path.to_string_lossy().to_string());
                    texts.push(format!("[attached image {}]", files.len()));
                }
                _ => return Err("Unsupported content part".into()),
            }
        }
        parts.push(json!({"role": role, "content": texts.join("\n")}));
    }
    let mut prompt = String::from(
        "Follow these conversation messages in order. Image attachments correspond to the numbered references. Return only the requested completion, with no extra commentary.\n",
    );
    prompt.push_str(&serde_json::to_string(&parts).map_err(|e| e.to_string())?);
    Ok(PreparedConversation { prompt, files })
}

/// `title` is off because OpenCode otherwise makes a second, paid model call
/// for every request just to name a session nobody opens.
const AGENT_CONFIG: &str = r#"{"permission":{"*":"deny"},"agent":{"title":{"disable":true},"freefall-bridge":{"mode":"primary","permission":{"*":"deny"},"prompt":"Act as a completion endpoint. Follow the supplied system and user messages exactly. Return only the requested output. Do not use tools or perform actions."}}}"#;

/// Keep the user's own OpenCode and Claude Code setup (global AGENTS.md and
/// CLAUDE.md, skills, MCP servers, plugins) out of these requests: it would be
/// sent to the provider, and paid for, with every step. Only the provider
/// definitions are kept, for providers the user added there.
fn isolate_opencode(cmd: &mut Command, temp_dir: &Path) -> Result<()> {
    cmd.env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
        .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1")
        .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
        .env_remove("OPENCODE_CONFIG_CONTENT")
        .env_remove("OPENCODE_CONFIG_DIR");
    let own = crate::config::xdg_config_home().join("opencode");
    let mut kept = serde_json::Map::new();
    for name in ["config.json", "opencode.json", "opencode.jsonc"] {
        let Ok(text) = std::fs::read_to_string(own.join(name)) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&strip_json_comments(&text)) else {
            // Not readable here: keep the user's folder rather than lose a provider.
            return Ok(());
        };
        for key in ["provider", "enabled_providers", "disabled_providers"] {
            if let Some(part) = value.get(key) {
                kept.insert(key.into(), part.clone());
            }
        }
    }
    let dir = temp_dir.join("config/opencode");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("opencode.json"), Value::Object(kept).to_string())?;
    cmd.env("XDG_CONFIG_HOME", temp_dir.join("config"));
    Ok(())
}

/// JSON with comments and trailing commas, as OpenCode accepts it.
fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
        } else if c == '/' && chars.peek() == Some(&'/') {
            while chars.peek().is_some_and(|c| *c != '\n') {
                chars.next();
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut last = ' ';
            for c in chars.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
        } else {
            in_string = c == '"';
            if matches!(c, '}' | ']') {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
            }
            out.push(c);
        }
    }
    out
}

/// Set when the caller is gone, so its paid request is not left running.
struct CallerGone(Arc<AtomicBool>);

impl Drop for CallerGone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_opencode_completion(
    opencode_bin: &Path,
    agent: &str,
    model: &str,
    prompt: &str,
    files: &[String],
    temp_dir: &Path,
    timeout: Duration,
    gone: &AtomicBool,
) -> Result<String> {
    let config_path = temp_dir.join("opencode.json");
    std::fs::write(&config_path, AGENT_CONFIG)?;
    let mut cmd = Command::new(opencode_bin);
    cmd.args([
        "--standalone",
        "run",
        "--archived",
        "--format",
        "json",
        "--agent",
        agent,
        "--model",
        model,
    ]);
    // Before --file: some OpenCode versions read every word after it as a file.
    cmd.arg("Complete the supplied conversation. Return only the requested output.");
    for file in files {
        cmd.arg("--file").arg(file);
    }
    cmd.current_dir(temp_dir)
        .env("OPENCODE_CONFIG", &config_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolate_opencode(&mut cmd, temp_dir)?;
    // Its own group, so stopping it also stops the programs it started.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    crate::config::set_parent_death_signal(&mut cmd);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("spawning OpenCode at {}", opencode_bin.display()))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("OpenCode stdin missing"))?;
    let prompt_owned = prompt.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(prompt_owned.as_bytes());
    });
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("OpenCode stdout missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("OpenCode stderr missing"))?;
    let out_reader = std::thread::spawn(move || read_all(stdout));
    let err_reader = std::thread::spawn(move || read_all(stderr));

    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if gone.load(Ordering::SeqCst) => {
                stop_group(&mut child);
                return Err(anyhow!("the request was cancelled"));
            }
            None if started.elapsed() >= timeout => {
                stop_group(&mut child);
                return Err(anyhow!("OpenCode timed out after {}s", timeout.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(60)),
        }
    };
    let _ = writer.join();
    let stdout = out_reader.join().unwrap_or_default();
    let stderr_text = err_reader.join().unwrap_or_default();
    if !status.success() {
        let tail = stderr_text.trim();
        let tail: String = if tail.is_empty() {
            stdout
                .trim()
                .chars()
                .rev()
                .take(300)
                .collect::<String>()
                .chars()
                .rev()
                .collect()
        } else {
            tail.chars()
                .rev()
                .take(300)
                .collect::<String>()
                .chars()
                .rev()
                .collect()
        };
        return Err(anyhow!(
            "OpenCode exited with {}: {}",
            status.code().unwrap_or(-1),
            tail.replace('\n', " ")
        ));
    }

    let mut answer = String::new();
    for line in stdout.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(text) = event
                .get("part")
                .and_then(Value::as_object)
                .and_then(|p| p.get("text"))
                .and_then(Value::as_str)
            {
                answer.push_str(text);
            }
        }
    }
    Ok(answer)
}

fn stop_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn read_all<R: Read>(mut reader: R) -> String {
    let mut buf = Vec::new();
    let _ = reader.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

pub fn resolve_opencode_bin(cfg: &OpenCodeConfig) -> Option<PathBuf> {
    if let Some(path) = &cfg.bin {
        if path.is_file() {
            return Some(path.clone());
        }
    }
    let home = crate::config::home_dir();
    let local = home.join(".opencode/bin/opencode");
    if local.is_file() {
        return Some(local);
    }
    which("opencode")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Result<Self> {
        let path =
            std::env::temp_dir().join(format!("freefall-ui-oc-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn comments_and_trailing_commas_are_removed_outside_strings() {
        let text = "{ // note\n \"url\": \"http://a//b/*c*/\", /* x */ \"list\": [1, 2,],\n}";
        let value: Value = serde_json::from_str(&strip_json_comments(text)).unwrap();
        assert_eq!(value["url"], "http://a//b/*c*/");
        assert_eq!(value["list"], json!([1, 2]));
    }

    #[test]
    fn model_names_normalize() {
        assert_eq!(
            normalize_model("opencode-go/deepseek-v4.1-flash-fast").as_deref(),
            Some("opencode-go/deepseek-v4.1-flash-fast")
        );
        assert_eq!(
            normalize_model("deepseek-v4.1-flash").as_deref(),
            Some("opencode-go/deepseek-v4.1-flash")
        );
        assert_eq!(
            normalize_model("gpt-6-luna").as_deref(),
            Some("opencode-go/gpt-6-luna")
        );
        assert_eq!(
            normalize_model("opencode/big-pickle").as_deref(),
            Some("opencode/big-pickle")
        );
        assert_eq!(
            normalize_model("sarvam/gemma4").as_deref(),
            Some("sarvam/gemma4")
        );
        assert!(normalize_model("other").is_none());
    }

    #[test]
    fn conversation_extracts_text_and_images() {
        let dir = tempdir().unwrap();
        let img = base64::engine::general_purpose::STANDARD.encode(b"fake-png");
        let messages = vec![json!({
            "role": "user",
            "content": [
                {"type": "text", "text": "look at this"},
                {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{img}")}}
            ]
        })];
        let prepared = prepare_conversation(&messages, dir.path()).unwrap();
        assert_eq!(prepared.files.len(), 1);
        assert!(PreparedConversation::prompt_contains(
            &prepared,
            "attached image 1"
        ));
        assert!(prepared.prompt.contains("look at this"));
    }

    impl PreparedConversation {
        fn prompt_contains(p: &PreparedConversation, needle: &str) -> bool {
            p.prompt.contains(needle)
        }
    }

    #[test]
    fn rejects_bad_roles_and_remote_images() {
        let dir = tempdir().unwrap();
        assert!(
            prepare_conversation(&[json!({"role": "tool", "content": "x"})], dir.path()).is_err()
        );
        assert!(prepare_conversation(
            &[json!({
                "role": "user",
                "content": [{"type": "image_url", "image_url": {"url": "https://example.com/a.png"}}]
            })],
            dir.path()
        )
        .is_err());
    }
}
