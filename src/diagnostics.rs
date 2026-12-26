//! `doctor` checks shared by the CLI and the desktop Diagnostics page.

use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bridge::resolve_opencode_bin;
use crate::config::{home_dir, Config};
use crate::engine::Engine;
use crate::model_presets::PresetProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warn,
    Fail,
    Unknown,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Ok => "ok",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::Unknown => "unknown",
        }
    }
    pub fn symbol(self) -> &'static str {
        match self {
            CheckStatus::Ok => "✓",
            CheckStatus::Warn => "!",
            CheckStatus::Fail => "✗",
            CheckStatus::Unknown => "?",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub id: String,
    pub label: String,
    pub status: CheckStatus,
    pub detail: String,
}

impl Check {
    fn new(id: &str, label: &str, status: CheckStatus, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            status,
            detail: detail.into(),
        }
    }
}

impl Engine {
    /// Run all diagnostics. Starts the bridge (if possible) so its health is
    /// real, but never starts Whisper or a task.
    pub fn doctor(&self) -> Vec<Check> {
        let cfg = self.config();
        self.doctor_with_config(&cfg)
    }

    fn doctor_with_config(&self, cfg: &Config) -> Vec<Check> {
        let mut checks = Vec::new();
        let preset = cfg.selected_model();

        checks.push(Check::new(
            "config",
            "Configuration",
            CheckStatus::Ok,
            format!(
                "{} · model {} · mode {}{}",
                cfg.config_file_path().display(),
                preset.label,
                cfg.mode,
                if cfg.fake { " · fake demo" } else { "" }
            ),
        ));

        // OpenCode CLI and login.
        match resolve_opencode_bin(&cfg.opencode) {
            Some(path) => {
                let version = Command::new(&path)
                    .arg("--version")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .ok()
                    .and_then(|o| {
                        if o.status.success() {
                            Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
                        } else {
                            None
                        }
                    })
                    .filter(|v| !v.is_empty());
                checks.push(Check::new(
                    "opencode",
                    "OpenCode CLI",
                    CheckStatus::Ok,
                    match version {
                        Some(v) => format!("{} ({v})", path.display()),
                        None => path.display().to_string(),
                    },
                ));
                let auth = Command::new(&path)
                    .args(["auth", "list"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output();
                match auth {
                    Ok(out) if out.status.success() => {
                        let text = format!(
                            "{}{}",
                            String::from_utf8_lossy(&out.stdout),
                            String::from_utf8_lossy(&out.stderr)
                        );
                        let lower = text.to_ascii_lowercase();
                        if lower.contains("opencode") && lower.contains("stored") {
                            checks.push(Check::new(
                                "opencode-auth",
                                "OpenCode login",
                                CheckStatus::Ok,
                                "OpenCode credentials are stored (opencode auth list)",
                            ));
                        } else if lower.contains("opencode") {
                            checks.push(Check::new(
                                "opencode-auth",
                                "OpenCode login",
                                CheckStatus::Warn,
                                "OpenCode entry found; verify with `opencode auth list`",
                            ));
                        } else {
                            checks.push(Check::new(
                                "opencode-auth",
                                "OpenCode login",
                                CheckStatus::Fail,
                                "No stored OpenCode login. Run `opencode auth login`.",
                            ));
                        }
                    }
                    _ => checks.push(Check::new(
                        "opencode-auth",
                        "OpenCode login",
                        CheckStatus::Warn,
                        "Could not run `opencode auth list`",
                    )),
                }
            }
            None => checks.push(Check::new(
                "opencode",
                "OpenCode CLI",
                CheckStatus::Fail,
                "Not found. Install OpenCode or set opencode.bin / OPENCODE_BIN.",
            )),
        }

        // Local OpenCode bridge.
        let bridge_result = self.ensure_bridge();
        match bridge_result {
            Ok(info) => {
                let mut ok = true;
                let mut detail = format!("Listening on {} (token protected)", info.base_url);
                if let Ok(client) = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(3))
                    .no_proxy()
                    .build()
                {
                    let resp = client
                        .get(format!("{}/models", info.base_url))
                        .bearer_auth(&info.token)
                        .send();
                    match resp {
                        Ok(r) if r.status().is_success() => {
                            let models = r
                                .json::<serde_json::Value>()
                                .ok()
                                .and_then(|v| {
                                    v.get("data").and_then(|d| d.as_array()).map(|a| a.len())
                                })
                                .unwrap_or(0);
                            detail = format!("{} · {models} model ids advertised", info.base_url);
                        }
                        _ => {
                            ok = false;
                            detail = format!("{} did not answer /v1/models", info.base_url);
                        }
                    }
                }
                checks.push(Check::new(
                    "bridge",
                    "OpenCode bridge",
                    if ok {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    detail,
                ));
            }
            Err(err) => checks.push(Check::new(
                "bridge",
                "OpenCode bridge",
                if preset.provider.uses_bridge() {
                    CheckStatus::Fail
                } else {
                    CheckStatus::Warn
                },
                format!("{err:#}"),
            )),
        }

        // Freefall runtime.
        let apprun = cfg
            .freefall
            .apprun
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| {
                let p = home_dir().join(".local/opt/freefall/squashfs-root/AppRun");
                p.is_file().then_some(p)
            });
        match apprun {
            Some(path) => checks.push(Check::new(
                "apprun",
                "Freefall AppRun",
                CheckStatus::Ok,
                path.display().to_string(),
            )),
            None => checks.push(Check::new(
                "apprun",
                "Freefall AppRun",
                CheckStatus::Fail,
                "Not found at ~/.local/opt/freefall/squashfs-root/AppRun (set freefall.apprun)",
            )),
        }
        let client = home_dir().join(".local/opt/freefall/squashfs-root/usr/bin/freefall-linux");
        checks.push(Check::new(
            "client",
            "Freefall Linux client",
            if client.is_file() {
                CheckStatus::Ok
            } else {
                CheckStatus::Fail
            },
            if client.is_file() {
                client.display().to_string()
            } else {
                format!("Missing {}", client.display())
            },
        ));
        let pipewire = Command::new("sh")
            .args([
                "-c",
                "ldconfig -p 2>/dev/null | grep -q 'libpipewire-0.3.so'",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        checks.push(Check::new(
            "pipewire",
            "PipeWire library",
            if pipewire {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            if pipewire {
                "libpipewire-0.3.so available for screen capture"
            } else {
                "libpipewire-0.3.so not found; install PipeWire's library"
            },
        ));

        // Brain status.
        match self.brain_port() {
            Some(port) => checks.push(Check::new(
                "brain",
                "Freefall brain",
                CheckStatus::Ok,
                format!(
                    "Managed brain running on 127.0.0.1:{port} ({})",
                    preset.label
                ),
            )),
            None => checks.push(Check::new(
                "brain",
                "Freefall brain",
                CheckStatus::Unknown,
                format!(
                    "Starts automatically on the first task (configured port {})",
                    cfg.brain_port
                ),
            )),
        }

        // Whisper / voice.
        let whisper_files = cfg.whisper.binary.is_file() && cfg.whisper.model.is_file();
        let whisper_status = self.whisper_status();
        let whisper_detail = if let Some(err) = self.whisper_error() {
            Check::new("whisper", "Voice transcription", CheckStatus::Fail, err)
        } else if whisper_status.is_some() {
            Check::new(
                "whisper",
                "Voice transcription",
                CheckStatus::Ok,
                format!(
                    "Local Whisper server ready (language {})",
                    if cfg.whisper.language.is_empty() {
                        "auto"
                    } else {
                        cfg.whisper.language.as_str()
                    }
                ),
            )
        } else if cfg
            .whisper
            .url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            Check::new(
                "whisper",
                "Voice transcription",
                CheckStatus::Ok,
                format!(
                    "External Whisper URL {}",
                    cfg.whisper.url.as_deref().unwrap_or("")
                ),
            )
        } else if whisper_files {
            Check::new(
                "whisper",
                "Voice transcription",
                CheckStatus::Ok,
                format!(
                    "Will start automatically: {} · model {}",
                    cfg.whisper.binary.display(),
                    cfg.whisper.model.display()
                ),
            )
        } else {
            Check::new(
                "whisper",
                "Voice transcription",
                CheckStatus::Fail,
                format!(
                    "Missing Whisper binary or model (binary={}, model={})",
                    cfg.whisper.binary.display(),
                    cfg.whisper.model.display()
                ),
            )
        };
        checks.push(whisper_detail);
        checks.push(Check::new(
            "recorder",
            "Microphone recorder",
            if cfg.recorder.is_file() {
                CheckStatus::Ok
            } else {
                CheckStatus::Fail
            },
            if cfg.recorder.is_file() {
                format!("{} (pw-record)", cfg.recorder.display())
            } else {
                format!("Missing recorder at {}", cfg.recorder.display())
            },
        ));

        // Model availability.
        match preset.provider {
            PresetProvider::OpenCodeGo | PresetProvider::OpenCode | PresetProvider::Sarvam => {
                let ok =
                    resolve_opencode_bin(&cfg.opencode).is_some() && self.bridge_status().is_some();
                checks.push(Check::new(
                    "model",
                    "Selected model",
                    if ok {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    format!("{} — deploy via OpenCode bridge", preset.label),
                ));
            }
            PresetProvider::Ollama => {
                let url = "http://127.0.0.1:11434/v1/models";
                let reachable = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_millis(900))
                    .no_proxy()
                    .build()
                    .ok()
                    .and_then(|c| c.get(url).send().ok())
                    .map(|r| r.status().is_success())
                    .unwrap_or(false);
                checks.push(Check::new(
                    "model",
                    "Selected model",
                    if reachable {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    if reachable {
                        format!("{} — Ollama reachable at {url}", preset.label)
                    } else {
                        format!("{} — start `ollama serve` at {url}", preset.label)
                    },
                ));
            }
        }

        checks
    }
}

pub fn print_checks(checks: &[Check]) {
    for check in checks {
        println!(
            "  [{}] {:<24} {}",
            check.status.symbol(),
            check.label,
            check.detail
        );
    }
    let failures = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    let warnings = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Warn)
        .count();
    println!();
    if failures == 0 {
        println!(
            "Ready: {failures} failed, {warnings} warning{}",
            if warnings == 1 { "" } else { "s" }
        );
    } else {
        println!("{failures} check(s) failed, {warnings} warning(s)");
    }
}
