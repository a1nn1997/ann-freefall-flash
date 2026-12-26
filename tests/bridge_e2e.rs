use std::time::Duration;

use flash_freefall::bridge::BridgeServer;
use flash_freefall::config::OpenCodeConfig;

#[test]
fn bridge_serves_models_chat_and_stream_with_mock_opencode() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mock-opencode");
    std::fs::write(
        &script,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{\"type\":\"text\",\"part\":{\"text\":\"OK\"}}'\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
    }

    let mut cfg = OpenCodeConfig::default();
    cfg.bin = Some(script);
    cfg.timeout_secs = 10;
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

    // Model list requires the bearer token.
    let resp = client
        .get(format!("{}/models", info.base_url))
        .bearer_auth(&info.token)
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let models: serde_json::Value = resp.json().unwrap();
    assert!(models["data"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == "opencode-go/deepseek-v4.1-flash"));

    // Non-streaming completion.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "opencode-go/deepseek-v4.1-flash",
            "messages": [{"role": "user", "content": "Say OK"}]
        }))
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let value: serde_json::Value = resp.json().unwrap();
    assert_eq!(value["choices"][0]["message"]["content"], "OK");

    // Streaming completion for the fast lane.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "deepseek-v4.1-flash-fast",
            "stream": true,
            "messages": [{"role": "user", "content": "Say OK"}]
        }))
        .send()
        .unwrap();
    assert!(resp.status().is_success());
    let body = resp.text().unwrap();
    assert!(body.contains("chat.completion.chunk"));
    assert!(body.contains("\"content\":\"OK\""));
    assert!(body.contains("data: [DONE]"));

    // Unsupported model is a 400.
    let resp = client
        .post(format!("{}/chat/completions", info.base_url))
        .bearer_auth(&info.token)
        .json(&serde_json::json!({
            "model": "other",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
}

/// A cancelled request must not leave a paid OpenCode run behind, and the next
/// request must not find the bridge busy.
#[cfg(target_os = "linux")]
#[test]
fn a_cancelled_request_stops_opencode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = dir.path().join("slow-opencode");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat >/dev/null\nsleep 30 &\necho $! > '{}'\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let server = BridgeServer::start(
        0,
        &OpenCodeConfig {
            bin: Some(script),
            ..OpenCodeConfig::default()
        },
    )
    .unwrap();
    let send = |timeout: u64| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(timeout))
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}/chat/completions", server.info().base_url))
            .bearer_auth(&server.info().token)
            .json(&serde_json::json!({
                "model": "opencode-go/deepseek-v4.1-flash",
                "messages": [{"role": "user", "content": "hi"}],
            }))
            .send()
    };
    assert!(send(1000).unwrap_err().is_timeout());
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let proc_dir = std::path::PathBuf::from(format!("/proc/{}", pid.trim()));
    for _ in 0..40 {
        let gone =
            std::fs::read_to_string(proc_dir.join("stat")).map_or(true, |s| s.contains(") Z "));
        if gone {
            assert!(send(500).unwrap_err().is_timeout(), "accepted, not 429");
            assert_eq!(server.calls(), 2);
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("OpenCode was still running after the caller left");
}
