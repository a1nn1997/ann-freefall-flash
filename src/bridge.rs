//! Vendor-neutral loopback model gateway.
//!
//! The desktop runtime talks Chat Completions to this local OpenAI-compatible
//! endpoint. Requests are forwarded to the selected upstream provider: a
//! built-in preset or any custom OpenAI-compatible base URL/model configured
//! by the user. No external CLI and no specific model vendor is required.

use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use bytes::Bytes;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::config::{Config, ProviderConfig};
use crate::model_presets::{find_model_preset, PresetProvider};

const MAX_BODY_BYTES: usize = 24_000_000;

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
    provider: ProviderConfig,
    timeout: Duration,
    client: reqwest::Client,
    slot: Arc<tokio::sync::Semaphore>,
    calls: Arc<AtomicU64>,
}

impl BridgeServer {
    /// Start the loopback gateway on `preferred_port` (falling back to an
    /// ephemeral loopback port when busy).
    pub fn start(preferred_port: u16, cfg: &Config) -> Result<Self> {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let listener = bind_loopback(preferred_port)?;
        let port = listener.local_addr()?.port();
        let base_url = format!("http://127.0.0.1:{port}/v1");
        let timeout = Duration::from_secs(cfg.provider.timeout_secs.max(10));

        let calls = Arc::new(AtomicU64::new(0));
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(10))
            .build()
            .context("building upstream provider HTTP client")?;
        let state = Arc::new(BridgeState {
            token: token.clone(),
            provider: cfg.provider.clone(),
            timeout,
            client,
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
            .name("ann-model-gateway".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        eprintln!("gateway runtime error: {err}");
                        return;
                    }
                };
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(l) => l,
                        Err(err) => {
                            eprintln!("gateway listener error: {err}");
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
            .context("spawning model gateway thread")?;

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
                return Err(anyhow!("model gateway did not become ready on port {port}"));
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

    /// Model requests forwarded since the gateway started.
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
                .context("binding ephemeral port for model gateway")?;
            listener.set_nonblocking(true)?;
            Ok(listener)
        }
        Err(err) => Err(err).context("binding port for model gateway"),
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

fn bearer_matches(headers: &HeaderMap, token: &str) -> bool {
    let expected = format!("Bearer {token}");
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == expected)
        .unwrap_or(false)
}

fn env_key(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn custom_api_key(provider: &ProviderConfig) -> Option<String> {
    env_key("ANN_API_KEY")
        .or_else(|| env_key("FREEFALL_UI_API_KEY"))
        .or_else(|| provider.api_key.clone().filter(|v| !v.trim().is_empty()))
}

fn provider_api_key(provider: PresetProvider) -> Option<String> {
    match provider {
        PresetProvider::OpenCodeGo | PresetProvider::OpenCode => env_key("OPENCODE_API_KEY"),
        PresetProvider::Sarvam => env_key("SARVAM_API_KEY"),
        PresetProvider::Custom => None,
        PresetProvider::Ollama => None,
    }
}

struct Upstream {
    base_url: String,
    model: String,
    api_key: Option<String>,
}

/// OpenCode's inference API expects coding-agent clients to identify themselves
/// and keep a stable per-conversation session header. Other OpenAI-compatible
/// endpoints should not receive headers they do not understand.
fn is_opencode_inference_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .map(|u| u.host_str() == Some("opencode.ai") && u.path().contains("/inference"))
        .unwrap_or(false)
}

/// Stable per-conversation identifier for OpenCode Go. It hashes the first
/// system/developer and user messages so every turn in one conversation reuses
/// the same routing/cache key, while different conversations get different ids.
fn conversation_session_id(messages: &[Value]) -> String {
    let mut system = None;
    let mut user = None;
    for message in messages {
        match message.get("role").and_then(Value::as_str) {
            Some("system" | "developer") if system.is_none() => system = Some(message),
            Some("user") if user.is_none() => user = Some(message),
            _ => {}
        }
        if system.is_some() && user.is_some() {
            break;
        }
    }
    // 128-bit FNV-1a: deterministic across runs and independent of std's
    // randomly seeded hasher, which is what makes it useful for prompt caching.
    let mut hash: u128 = 0x6c62272e07bb014262b821756295c58d;
    let prime: u128 = 0x0000000001000000000000000000013b;
    for (label, message) in [("system", system), ("user", user)] {
        let Some(message) = message else { continue };
        let encoded = serde_json::to_vec(message).unwrap_or_default();
        for byte in label
            .as_bytes()
            .iter()
            .chain(b"\n")
            .chain(encoded.iter())
            .chain(b"\n")
        {
            hash ^= u128::from(*byte);
            hash = hash.wrapping_mul(prime);
        }
    }
    format!("ann-voice-{hash:032x}")
}

fn resolve_upstream(requested_model: &str, custom: &ProviderConfig) -> Result<Upstream, String> {
    // Explicit custom model reference from the desktop runtime.
    if let Some(rest) = requested_model.strip_prefix("custom/") {
        if custom.base_url.trim().is_empty() {
            return Err(
                "Custom provider base URL is not configured. Set provider.base_url or ANN_BASE_URL."
                    .into(),
            );
        }
        let model = if custom.model.trim().is_empty() {
            rest.trim().to_string()
        } else {
            custom.model.trim().to_string()
        };
        return Ok(Upstream {
            base_url: custom.base_url.trim().trim_end_matches('/').to_string(),
            model,
            api_key: custom_api_key(custom),
        });
    }

    if let Some(preset) = find_model_preset(requested_model) {
        return match preset.provider {
            PresetProvider::Custom => {
                if custom.base_url.trim().is_empty() {
                    Err(
                        "Custom provider base URL is not configured. Set provider.base_url or ANN_BASE_URL."
                            .into(),
                    )
                } else {
                    Ok(Upstream {
                        base_url: custom.base_url.trim().trim_end_matches('/').to_string(),
                        model: if custom.model.trim().is_empty() {
                            "model".into()
                        } else {
                            custom.model.trim().to_string()
                        },
                        api_key: custom_api_key(custom),
                    })
                }
            }
            PresetProvider::Ollama => Ok(Upstream {
                base_url: crate::model_presets::OLLAMA_BASE_URL.to_string(),
                model: preset.model.to_string(),
                api_key: None,
            }),
            provider => Ok(Upstream {
                base_url: preset.base_url.to_string(),
                model: preset.model.to_string(),
                api_key: provider_api_key(provider),
            }),
        };
    }

    // Universal fallback: forward any model id to the configured custom
    // OpenAI-compatible endpoint.
    if !custom.base_url.trim().is_empty() {
        return Ok(Upstream {
            base_url: custom.base_url.trim().trim_end_matches('/').to_string(),
            model: requested_model.trim().to_string(),
            api_key: custom_api_key(custom),
        });
    }
    Err(format!(
        "Unsupported model `{requested_model}`. Pick a built-in preset or configure the custom provider (provider.base_url + provider.model, or ANN_BASE_URL + ANN_MODEL)."
    ))
}

async fn models_handler(State(state): State<Arc<BridgeState>>, headers: HeaderMap) -> Response {
    if !bearer_matches(&headers, &state.token) {
        return error_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut models: Vec<Value> = Vec::new();
    for preset in crate::model_presets::MODEL_PRESETS {
        if !preset.provider.uses_bridge() {
            continue;
        }
        if preset.provider == PresetProvider::Custom {
            if !state.provider.model.trim().is_empty() {
                let id = format!("custom/{}", state.provider.model.trim());
                if seen.insert(id.clone()) {
                    models.push(json!({"id": id, "object": "model", "owned_by": "custom"}));
                }
            }
            continue;
        }
        let id = preset.bridge_model_id();
        if seen.insert(id.clone()) {
            models.push(json!({
                "id": id,
                "object": "model",
                "owned_by": preset.provider.slug(),
            }));
        }
    }
    // Keep the legacy bare DeepSeek ids working for already-saved configs.
    for id in ["deepseek-v4.1-flash-fast", "deepseek-v4.1-flash"] {
        if seen.insert(id.to_string()) {
            models.push(json!({"id": id, "object": "model"}));
        }
    }
    json_response(StatusCode::OK, json!({"object": "list", "data": models}))
}

async fn chat_handler(
    State(state): State<Arc<BridgeState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !bearer_matches(&headers, &state.token) {
        return error_response(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let request: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "Invalid JSON request"),
    };
    let Some(object) = request.as_object() else {
        return error_response(StatusCode::BAD_REQUEST, "Expected a JSON object");
    };
    let requested_model = match object.get("model").and_then(Value::as_str) {
        Some(model) if !model.trim().is_empty() => model.trim().to_string(),
        _ => return error_response(StatusCode::BAD_REQUEST, "Model required"),
    };
    match object.get("messages").and_then(Value::as_array) {
        Some(m) if !m.is_empty() => {}
        _ => return error_response(StatusCode::BAD_REQUEST, "Messages required"),
    }
    let stream = object
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let upstream = match resolve_upstream(&requested_model, &state.provider) {
        Ok(u) => u,
        Err(message) => return error_response(StatusCode::BAD_REQUEST, message),
    };
    let opencode_session = is_opencode_inference_url(&upstream.base_url).then(|| {
        let messages = request
            .get("messages")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        conversation_session_id(messages)
    });

    let permit = match state.slot.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error_response(StatusCode::TOO_MANY_REQUESTS, "Model gateway busy"),
    };

    // Upstream always answers non-streaming. If the local caller asked for
    // stream=true we wrap the complete answer as standard SSE chunks.
    let mut forwarded = request.clone();
    if let Some(obj) = forwarded.as_object_mut() {
        obj.insert("model".into(), json!(upstream.model));
        obj.insert("stream".into(), json!(false));
        obj.remove("stream_options");
    }
    let url = format!(
        "{}/chat/completions",
        upstream.base_url.trim_end_matches('/')
    );
    let mut req = state
        .client
        .post(&url)
        .header(header::CONTENT_TYPE, "application/json")
        .json(&forwarded);
    if let Some(key) = upstream.api_key.as_deref() {
        req = req.bearer_auth(key);
    }
    if let Some(session) = opencode_session.as_deref() {
        req = req.header("x-opencode-session", session).header(
            "User-Agent",
            concat!("Ann-Voice-Agent/", env!("CARGO_PKG_VERSION")),
        );
    }
    state.calls.fetch_add(1, Ordering::SeqCst);
    let resp = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            drop(permit);
            let detail = if err.is_timeout() {
                format!("provider timed out after {}s", state.timeout.as_secs())
            } else {
                format!("provider request failed: {err}")
            };
            return error_response(StatusCode::BAD_GATEWAY, detail);
        }
    };
    let status = resp.status();
    let text = match resp.text().await {
        Ok(t) => t,
        Err(err) => {
            drop(permit);
            return error_response(
                StatusCode::BAD_GATEWAY,
                format!("reading provider response failed: {err}"),
            );
        }
    };
    drop(permit);

    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => {
            if status.is_success() {
                return error_response(
                    StatusCode::BAD_GATEWAY,
                    "provider returned a non-JSON response",
                );
            }
            return error_response(
                StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
                format!("provider returned HTTP {status}"),
            );
        }
    };
    if !status.is_success() {
        let mapped = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        // Preserve the upstream JSON error shape when present.
        if value.get("error").is_some() {
            return json_response(mapped, value);
        }
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("provider returned HTTP {status}"));
        return error_response(mapped, message);
    }

    if !stream {
        return json_response(StatusCode::OK, value);
    }

    let answer = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if answer.trim().is_empty() {
        return error_response(StatusCode::BAD_GATEWAY, "Provider returned no text");
    }
    let full_model = format!("custom/{}", upstream.model);
    let id = format!("chatcmpl-{}", uuid::Uuid::new_v4().simple());
    let created = chrono::Utc::now().timestamp();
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
    let mut out = String::new();
    for chunk in chunks {
        out.push_str("data: ");
        out.push_str(&chunk.to_string());
        out.push_str("\n\n");
    }
    out.push_str("data: [DONE]\n\n");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(out))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_opencode_inference_endpoints_only() {
        assert!(is_opencode_inference_url(
            "https://opencode.ai/inference/go/openai/v1"
        ));
        assert!(is_opencode_inference_url(
            "https://opencode.ai/inference/openai/v1"
        ));
        assert!(!is_opencode_inference_url("https://api.sarvam.ai/v2"));
        assert!(!is_opencode_inference_url("https://opencode.ai.example/v1"));
        assert!(!is_opencode_inference_url("not a url"));
    }

    #[test]
    fn opencode_session_id_is_stable_per_conversation() {
        let system = json!({"role": "system", "content": "system A"});
        let user = json!({"role": "user", "content": "hello"});
        let assistant = json!({"role": "assistant", "content": "hi"});
        let tool = json!({"role": "tool", "content": "result"});
        let one = conversation_session_id(&[system.clone(), user.clone()]);
        let two = conversation_session_id(&[system.clone(), user.clone(), assistant, tool]);
        assert_eq!(one, two);
        assert!(one.starts_with("ann-voice-"));
        assert_eq!(one.len(), "ann-voice-".len() + 32);

        let different_user = json!({"role": "user", "content": "different"});
        let other = conversation_session_id(&[system, different_user]);
        assert_ne!(one, other);
    }
}
