use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flash_freefall::bridge::BridgeServer;
use flash_freefall::config::{Config, ProviderConfig};

#[derive(Debug, Clone)]
struct SeenRequest {
    path: String,
    auth: String,
    body: serde_json::Value,
}

fn spawn_mock_upstream() -> (String, Arc<Mutex<Vec<SeenRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let seen = seen_bg.clone();
            std::thread::spawn(move || handle_mock(stream, seen));
        }
    });
    (format!("http://{addr}/v1"), seen)
}

fn handle_mock(mut stream: TcpStream, seen: Arc<Mutex<Vec<SeenRequest>>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_string();
    let mut content_length = 0usize;
    let mut auth = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trim = line.trim_end_matches(['\r', '\n']);
        if trim.is_empty() {
            break;
        }
        if let Some((name, value)) = trim.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            } else if name.eq_ignore_ascii_case("authorization") {
                auth = value.trim().to_string();
            }
        }
    }
    let mut body_bytes = vec![0u8; content_length];
    let _ = reader.read_exact(&mut body_bytes);
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).unwrap_or_else(|_| serde_json::json!({}));
    seen.lock().unwrap().push(SeenRequest {
        path: path.clone(),
        auth,
        body: body.clone(),
    });

    let (status, response) = if path == "/v1/models" {
        (
            "200 OK",
            serde_json::json!({
                "object": "list",
                "data": [{"id": "upstream-model", "object": "model"}]
            }),
        )
    } else if path == "/v1/chat/completions" {
        let model = body["model"].as_str().unwrap_or("unknown").to_string();
        let user = body["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if model == "slow-model" || user == "slow" {
            std::thread::sleep(Duration::from_millis(700));
        }
        if user == "fail" {
            (
                "401 Unauthorized",
                serde_json::json!({"error": {"message": "upstream key rejected", "type": "auth"}}),
            )
        } else {
            (
                "200 OK",
                serde_json::json!({
                    "id": "upstream-1",
                    "object": "chat.completion",
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {"role": "assistant", "content": format!("OK:{model}")}
                    }],
                    "usage": {"prompt_tokens": 2, "completion_tokens": 2, "total_tokens": 4}
                }),
            )
        }
    } else {
        ("404 Not Found", serde_json::json!({"error": "not found"}))
    };
    let body = response.to_string();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(reply.as_bytes());
    let _ = stream.flush();
}

fn custom_config(base_url: &str) -> Config {
    Config {
        model: "custom".into(),
        provider: ProviderConfig {
            label: "Mock provider".into(),
            base_url: base_url.to_string(),
            model: "test-model".into(),
            api_key: Some("upstream-key".into()),
            timeout_secs: 10,
        },
        ..Config::default()
    }
}

#[test]
fn bridge_is_a_vendor_neutral_openai_proxy_with_models_chat_and_stream() {
    let (upstream, seen) = spawn_mock_upstream();
    let cfg = custom_config(&upstream);
    let server = BridgeServer::start(0, &cfg).unwrap();
    let info = server.info().clone();
    assert!(server.healthy());

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .build()
        .unwrap();

    // Unauthorized requests are rejected.
    let resp = client
        .get(format!("{}/models", info.base_url))
        .send()
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);

    // Model list includes the configured custom model and compatibility presets.
    let resp = client
        .get(format!("{}/models", info.base_url))
        .bearer_auth(&info.token)
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let models: serde_json::Value = resp.json().unwrap();
    let ids: Vec<&str> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(ids.contains(&"custom/test-model"), "{ids:?}");
    assert!(ids.contains(&"opencode-go/deepseek-v4.1-flash"), "{ids:?}");

    // Non-streaming completion via the custom provider.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "custom/test-model",
            "messages": [{"role": "user", "content": "Say OK"}]
        }))
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let value: serde_json::Value = resp.json().unwrap();
    assert_eq!(value["choices"][0]["message"]["content"], "OK:test-model");
    assert_eq!(value["usage"]["total_tokens"], 4);

    // Streaming request is wrapped into standard SSE chunks.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "custom/test-model",
            "stream": true,
            "messages": [{"role": "user", "content": "Say OK"}]
        }))
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let body = resp.text().unwrap();
    assert!(body.contains("chat.completion.chunk"));
    assert!(body.contains("\"content\":\"OK:test-model\""));
    assert!(body.contains("data: [DONE]"));

    // Any arbitrary model id is forwarded to the configured custom endpoint.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "any-vendor-any-model",
            "messages": [{"role": "user", "content": "hello"}]
        }))
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let value: serde_json::Value = resp.json().unwrap();
    assert_eq!(
        value["choices"][0]["message"]["content"],
        "OK:any-vendor-any-model"
    );

    // Upstream auth failures are passed back with the provider status.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "custom/test-model",
            "messages": [{"role": "user", "content": "fail"}]
        }))
        .send()
        .unwrap();
    assert_eq!(resp.status().as_u16(), 401);
    let value: serde_json::Value = resp.json().unwrap();
    assert_eq!(value["error"]["message"], "upstream key rejected");

    let requests = seen.lock().unwrap();
    assert!(requests
        .iter()
        .all(|r| r.path == "/v1/chat/completions" && r.auth == "Bearer upstream-key"));
    assert!(requests
        .iter()
        .any(|r| r.body["model"] == "test-model" && r.body["stream"] == false));
    assert!(requests.iter().all(|r| r.body["stream"] == false));
}

#[test]
fn bridge_allows_one_in_flight_request_and_recovers_for_the_next() {
    let (upstream, _seen) = spawn_mock_upstream();
    let cfg = custom_config(&upstream);
    let server = Arc::new(BridgeServer::start(0, &cfg).unwrap());
    let base = server.info().base_url.clone();
    let token = server.info().token.clone();

    let first = {
        let base = base.clone();
        let token = token.clone();
        std::thread::spawn(move || {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(10))
                .no_proxy()
                .build()
                .unwrap()
                .post(format!("{base}/chat/completions"))
                .bearer_auth(token)
                .json(&serde_json::json!({
                    "model": "slow-model",
                    "messages": [{"role": "user", "content": "wait"}]
                }))
                .send()
                .unwrap()
                .status()
                .as_u16()
        })
    };
    // Let the first request reach the gateway and occupy the single slot.
    std::thread::sleep(Duration::from_millis(120));
    let busy = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{base}/chat/completions"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "model": "custom/test-model",
            "messages": [{"role": "user", "content": "second"}]
        }))
        .send()
        .unwrap();
    assert_eq!(busy.status().as_u16(), 429);
    assert_eq!(first.join().unwrap(), 200);

    let next = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{base}/chat/completions"))
        .bearer_auth(&token)
        .json(&serde_json::json!({
            "model": "custom/test-model",
            "messages": [{"role": "user", "content": "third"}]
        }))
        .send()
        .unwrap();
    assert_eq!(next.status().as_u16(), 200);
    assert_eq!(server.calls(), 2);
}
