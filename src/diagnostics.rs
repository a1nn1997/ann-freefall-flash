//! `doctor` checks shared by the CLI and the desktop Diagnostics page.

use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::{home_dir, which, Config, RuntimeBackend};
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
                cfg.model_label(),
                cfg.mode,
                if cfg.fake { " · fake demo" } else { "" }
            ),
        ));

        // Model provider configuration (vendor-neutral).
        let provider_label = cfg.model_label();
        let provider_base = cfg.provider_base_url();
        let provider_key = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
        };
        let (p_status, p_detail) = match preset.provider {
            PresetProvider::Custom => {
                if provider_base.trim().is_empty() || cfg.provider.model.trim().is_empty() {
                    (
                        CheckStatus::Fail,
                        "Custom provider needs a base URL and model id (Settings → Model provider, provider.base_url/model, or ANN_BASE_URL + ANN_MODEL)".to_string(),
                    )
                } else {
                    let key = if provider_key("ANN_API_KEY")
                        || cfg
                            .provider
                            .api_key
                            .as_deref()
                            .map(|v| !v.trim().is_empty())
                            .unwrap_or(false)
                    {
                        "API key configured"
                    } else {
                        "no API key (fine for local endpoints)"
                    };
                    (
                        CheckStatus::Ok,
                        format!(
                            "{} · {provider_base} · model {} · {key}",
                            provider_label, cfg.provider.model
                        ),
                    )
                }
            }
            PresetProvider::OpenCodeGo | PresetProvider::OpenCode => {
                let configured = provider_key("OPENCODE_API_KEY");
                (
                    if configured {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    format!(
                        "{provider_label} · {provider_base} · {}",
                        if configured {
                            "OPENCODE_API_KEY configured"
                        } else {
                            "set OPENCODE_API_KEY for hosted requests"
                        }
                    ),
                )
            }
            PresetProvider::Sarvam => {
                let configured = provider_key("SARVAM_API_KEY");
                (
                    if configured {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    format!(
                        "{provider_label} · {provider_base} · {}",
                        if configured {
                            "SARVAM_API_KEY configured"
                        } else {
                            "set SARVAM_API_KEY for hosted requests"
                        }
                    ),
                )
            }
            PresetProvider::Ollama => (
                CheckStatus::Ok,
                format!("{provider_label} · local Ollama at {provider_base}"),
            ),
        };
        checks.push(Check::new("provider", "Model provider", p_status, p_detail));

        // Local vendor-neutral model gateway.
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
                    "Model gateway",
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
                "Model gateway",
                if preset.provider.uses_bridge() {
                    CheckStatus::Fail
                } else {
                    CheckStatus::Warn
                },
                format!("{err:#}"),
            )),
        }

        // Desktop runtime adapter.
        match cfg.runtime.backend {
            RuntimeBackend::Command => {
                let command = cfg
                    .runtime
                    .command
                    .as_deref()
                    .and_then(|path| which(&path.to_string_lossy()));
                match command {
                    Some(path) => checks.push(Check::new(
                        "runtime",
                        "Desktop runtime",
                        CheckStatus::Ok,
                        format!("command backend · {}", path.display()),
                    )),
                    None => checks.push(Check::new(
                        "runtime",
                        "Desktop runtime",
                        CheckStatus::Fail,
                        "command backend needs an executable runtime.command or ANN_RUNTIME_COMMAND",
                    )),
                }
            }
            RuntimeBackend::Freefall => {
                let apprun = cfg
                    .runtime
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
                        "Desktop runtime (Freefall adapter)",
                        CheckStatus::Ok,
                        path.display().to_string(),
                    )),
                    None => checks.push(Check::new(
                        "apprun",
                        "Desktop runtime (Freefall adapter)",
                        CheckStatus::Fail,
                        "Not found at ~/.local/opt/freefall/squashfs-root/AppRun (set runtime.apprun or ANN_RUNTIME_APPRUN)",
                    )),
                }
                let client =
                    home_dir().join(".local/opt/freefall/squashfs-root/usr/bin/freefall-linux");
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
                match self.brain_port() {
                    Some(port) => checks.push(Check::new(
                        "brain",
                        "Freefall brain",
                        CheckStatus::Ok,
                        format!(
                            "Managed brain running on 127.0.0.1:{port} ({})",
                            provider_label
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
            }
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
            PresetProvider::Custom => {
                let ok = !cfg.provider.base_url.trim().is_empty()
                    && !cfg.provider.model.trim().is_empty()
                    && self.bridge_status().is_some();
                checks.push(Check::new(
                    "model",
                    "Selected model",
                    if ok {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    if ok {
                        format!(
                            "{} — routed through the local model gateway to {}",
                            cfg.model_label(),
                            cfg.provider.base_url
                        )
                    } else {
                        "Configure the custom provider base URL and model id".into()
                    },
                ));
            }
            PresetProvider::OpenCodeGo | PresetProvider::OpenCode | PresetProvider::Sarvam => {
                let ok = self.bridge_status().is_some();
                checks.push(Check::new(
                    "model",
                    "Selected model",
                    if ok {
                        CheckStatus::Ok
                    } else {
                        CheckStatus::Warn
                    },
                    format!(
                        "{} — routed through the local model gateway",
                        provider_label
                    ),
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
                        format!("{} — Ollama reachable at {url}", provider_label)
                    } else {
                        format!("{} — start `ollama serve` at {url}", provider_label)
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
