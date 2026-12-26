//! Selectable planner models shared by the CLI, desktop UI and model gateway.
//!
//! The preset catalog covers convenient hosted providers and local Ollama.
//! The `custom` preset routes any user-supplied OpenAI-compatible base URL,
//! API key and model id through the local loopback gateway. Local Ollama
//! presets are passed to the desktop runtime directly so the same picker works
//! offline too.

use anyhow::{bail, Result};

pub const OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434/v1";
pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/inference/go/openai/v1";
pub const OPENCODE_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";
pub const SARVAM_BASE_URL: &str = "https://api.sarvam.ai/v2";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PresetProvider {
    Custom,
    Ollama,
    OpenCodeGo,
    OpenCode,
    Sarvam,
}

impl PresetProvider {
    pub fn label(self) -> &'static str {
        match self {
            PresetProvider::Custom => "Custom provider",
            PresetProvider::Ollama => "Ollama",
            PresetProvider::OpenCodeGo => "OpenCode Go",
            PresetProvider::OpenCode => "OpenCode",
            PresetProvider::Sarvam => "Sarvam AI",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            PresetProvider::Custom => "custom",
            PresetProvider::Ollama => "ollama",
            PresetProvider::OpenCodeGo => "opencode-go",
            PresetProvider::OpenCode => "opencode",
            PresetProvider::Sarvam => "sarvam",
        }
    }

    /// Whether this provider is served through the local model gateway.
    pub fn uses_bridge(self) -> bool {
        !matches!(self, PresetProvider::Ollama)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ModelPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub model: &'static str,
    pub provider: PresetProvider,
    pub base_url: &'static str,
    pub context_window_tokens: usize,
    pub vision_capable: bool,
    pub detail: &'static str,
}

pub const MODEL_PRESETS: &[ModelPreset] = &[
    ModelPreset {
        id: "custom",
        label: "Custom provider",
        model: "any OpenAI-compatible model",
        provider: PresetProvider::Custom,
        base_url: "",
        context_window_tokens: 128000,
        vision_capable: false,
        detail: "Any OpenAI-compatible endpoint · configure base URL, model and key in Settings or ANN_* env vars",
    },
    ModelPreset {
        id: "qwen",
        label: "Qwen3.5 4B",
        model: "qwen3.5:4b",
        provider: PresetProvider::Ollama,
        base_url: OLLAMA_BASE_URL,
        context_window_tokens: 8192,
        vision_capable: true,
        detail: "Ollama · 8K context · text and image",
    },
    ModelPreset {
        id: "gemma",
        label: "Gemma 4 E4B",
        model: "gemma4:e4b",
        provider: PresetProvider::Ollama,
        base_url: OLLAMA_BASE_URL,
        context_window_tokens: 4096,
        vision_capable: true,
        detail: "Ollama · 4K context · text and image",
    },
    ModelPreset {
        id: "phi",
        label: "Phi-4 Mini Q4",
        model: "phi4-mini:3.8b-q4_K_M",
        provider: PresetProvider::Ollama,
        base_url: OLLAMA_BASE_URL,
        context_window_tokens: 8192,
        vision_capable: false,
        detail: "Ollama · 8K context · text · 2.5 GB",
    },
    ModelPreset {
        id: "deepseek-flash",
        label: "DeepSeek V4.1 Flash 1214",
        model: "deepseek-v4.1-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "deepseek-flash-fast",
        label: "DeepSeek V4.1 Flash 1214 Fast",
        model: "deepseek-v4.1-flash-fast",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · fast lane · text and image",
    },
    ModelPreset {
        id: "ollama-qwen3-0.6b",
        label: "Qwen3 0.6B",
        model: "qwen3:0.6b",
        provider: PresetProvider::Ollama,
        base_url: OLLAMA_BASE_URL,
        context_window_tokens: 32768,
        vision_capable: false,
        detail: "Ollama · 32K context · text",
    },
    ModelPreset {
        id: "opencode-go-beam-contributor",
        label: "Beam Contributor",
        model: "beam-contributor",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: false,
        detail: "OpenCode Go · 1048K context · text",
    },
    ModelPreset {
        id: "opencode-go-claude-haiku-5-5",
        label: "Claude Haiku 5.5",
        model: "claude-haiku-5-5",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-deepseek-v4-pro",
        label: "DeepSeek V4 Pro",
        model: "deepseek-v4-pro",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: false,
        detail: "OpenCode Go · 1M context · text",
    },
    ModelPreset {
        id: "opencode-go-gemini-4-argon",
        label: "Gemini 4 Argon",
        model: "gemini-4-argon",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-glm-5.3",
        label: "GLM-5.3",
        model: "glm-5.3",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: false,
        detail: "OpenCode Go · 1M context · text",
    },
    ModelPreset {
        id: "opencode-go-glm-5.3-fast",
        label: "GLM-5.3 Fast",
        model: "glm-5.3-fast",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: false,
        detail: "OpenCode Go · 1M context · text",
    },
    ModelPreset {
        id: "opencode-go-glm-5.3-flash",
        label: "GLM-5.3-Flash",
        model: "glm-5.3-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-glm-5.4",
        label: "GLM-5.4",
        model: "glm-5.4",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-gpt-5.6-luna",
        label: "GPT-5.6 Luna",
        model: "gpt-5.6-luna",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1050000,
        vision_capable: true,
        detail: "OpenCode Go · 1050K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-gpt-6-luna",
        label: "GPT-6 Luna",
        model: "gpt-6-luna",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1050000,
        vision_capable: true,
        detail: "OpenCode Go · 1050K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-grok-4.7",
        label: "Grok 4.7",
        model: "grok-4.7",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 500000,
        vision_capable: true,
        detail: "OpenCode Go · 500K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-hy4",
        label: "Hy4",
        model: "hy4",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-hy4-flash",
        label: "Hy4 flash",
        model: "hy4-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-iceman-contributor-free",
        label: "Iceman Contributor Free",
        model: "iceman-contributor-free",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 262144,
        vision_capable: false,
        detail: "OpenCode Go · 262K context · text",
    },
    ModelPreset {
        id: "opencode-go-kimi-k3",
        label: "Kimi K3",
        model: "kimi-k3",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-kimi-k3.1-pro",
        label: "Kimi K3.1 Pro",
        model: "kimi-k3.1-pro",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-kimi-k3.1-pro-fast",
        label: "Kimi K3.1 Pro Fast",
        model: "kimi-k3.1-pro-fast",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-kimi-k3.2-flash",
        label: "Kimi K3.2 Flash",
        model: "kimi-k3.2-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-longcat-2.5",
        label: "LongCat-2.5",
        model: "longcat-2.5",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-mimo-v2.6-flash",
        label: "MiMo-V2.6-Flash",
        model: "mimo-v2.6-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-mimo-v2.6-pro",
        label: "MiMo-V2.6-Pro",
        model: "mimo-v2.6-pro",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-minimax-m3",
        label: "MiniMax-M3",
        model: "minimax-m3",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-minimax-m3.1-flash",
        label: "MiniMax M3.1 Flash",
        model: "minimax-m3.1-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-minimax-m4",
        label: "MiniMax M4",
        model: "minimax-m4",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-muse-ember-1.1",
        label: "Muse Ember 1.1",
        model: "muse-ember-1.1",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode Go · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-go-qwen3.7-plus",
        label: "Qwen3.7 Plus",
        model: "qwen3.7-plus",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-qwen3.8-flash",
        label: "Qwen3.8 Flash",
        model: "qwen3.8-flash",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-qwen3.8-max",
        label: "Qwen3.8 Max",
        model: "qwen3.8-max",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-qwen4-max",
        label: "Qwen4 Max",
        model: "qwen4-max",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-step-5",
        label: "Step 5",
        model: "step-5",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1000000,
        vision_capable: true,
        detail: "OpenCode Go · 1M context · text and image",
    },
    ModelPreset {
        id: "opencode-go-subq-savant-1.4",
        label: "SubQ Savant 1.4",
        model: "subq-savant-1.4",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: false,
        detail: "OpenCode Go · 1048K context · text",
    },
    ModelPreset {
        id: "opencode-go-subq-savant-1.5",
        label: "SubQ Savant 1.5",
        model: "subq-savant-1.5",
        provider: PresetProvider::OpenCodeGo,
        base_url: OPENCODE_GO_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: false,
        detail: "OpenCode Go · 1048K context · text",
    },
    ModelPreset {
        id: "opencode-big-pickle",
        label: "Big Pickle",
        model: "big-pickle",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 200000,
        vision_capable: false,
        detail: "OpenCode · 200K context · text",
    },
    ModelPreset {
        id: "opencode-deepseek-v4.1-flash-free",
        label: "DeepSeek V4.1 Flash Free",
        model: "deepseek-v4.1-flash-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 200000,
        vision_capable: true,
        detail: "OpenCode · 200K context · text and image",
    },
    ModelPreset {
        id: "opencode-flint-v1.1-free",
        label: "Flint 1.1 Free",
        model: "flint-v1.1-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 262144,
        vision_capable: false,
        detail: "OpenCode · 262K context · text",
    },
    ModelPreset {
        id: "opencode-hy4-flash-free",
        label: "Hy4 flash Free",
        model: "hy4-flash-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-iceman-free",
        label: "Iceman Free",
        model: "iceman-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 262144,
        vision_capable: false,
        detail: "OpenCode · 262K context · text",
    },
    ModelPreset {
        id: "opencode-mimo-v2.6-flash-free",
        label: "MiMo-V2.6-Flash Free",
        model: "mimo-v2.6-flash-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 200000,
        vision_capable: true,
        detail: "OpenCode · 200K context · text and image",
    },
    ModelPreset {
        id: "opencode-muse-ember-1.1-free",
        label: "Muse Ember 1.1 Free",
        model: "muse-ember-1.1-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode · 1048K context · text and image",
    },
    ModelPreset {
        id: "opencode-nemotron-3.5-lightning-free",
        label: "Nemotron 3.5 Lightning Free",
        model: "nemotron-3.5-lightning-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 262144,
        vision_capable: false,
        detail: "OpenCode · 262K context · text",
    },
    ModelPreset {
        id: "opencode-nemotron-3.5-super-vl-free",
        label: "Nemotron 3.5 Super VL Free",
        model: "nemotron-3.5-super-vl-free",
        provider: PresetProvider::OpenCode,
        base_url: OPENCODE_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "OpenCode · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-deepseekv4.1-flash-1017",
        label: "DeepSeek V4.1 Flash 1017",
        model: "deepseekv4.1-flash-1017",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "Sarvam AI · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-deepseekv4.1-flash-1017-interactive",
        label: "DeepSeek V4.1 Flash 1017 Interactive",
        model: "deepseekv4.1-flash-1017-interactive",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "Sarvam AI · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-deepseekv4.1-flash-1214",
        label: "DeepSeek V4.1 Flash 1214",
        model: "deepseekv4.1-flash-1214",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "Sarvam AI · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-gemma4",
        label: "Gemma 4 31B IT",
        model: "gemma4",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 262144,
        vision_capable: true,
        detail: "Sarvam AI · 262K context · text and image",
    },
    ModelPreset {
        id: "sarvam-glm5.3",
        label: "GLM-5.3",
        model: "glm5.3",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: false,
        detail: "Sarvam AI · 1048K context · text",
    },
    ModelPreset {
        id: "sarvam-glm5.3-flash",
        label: "GLM-5.3-Flash",
        model: "glm5.3-flash",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "Sarvam AI · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-qwen38-27b",
        label: "Qwen3.8 27B",
        model: "qwen38-27b",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 1048576,
        vision_capable: true,
        detail: "Sarvam AI · 1048K context · text and image",
    },
    ModelPreset {
        id: "sarvam-sarvam-105b",
        label: "Sarvam-105B",
        model: "sarvam-105b",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 128000,
        vision_capable: false,
        detail: "Sarvam AI · 128K context · text",
    },
    ModelPreset {
        id: "sarvam-sarvam-105b-conversations",
        label: "Sarvam-105B Conversations",
        model: "sarvam-105b-conversations",
        provider: PresetProvider::Sarvam,
        base_url: SARVAM_BASE_URL,
        context_window_tokens: 32000,
        vision_capable: false,
        detail: "Sarvam AI · 32K context · text",
    },
];

fn normalize_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' {
            out.push(ch);
            last_sep = false;
        } else if !last_sep {
            out.push('-');
            last_sep = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn canonical_alias(normalized: &str) -> Option<&'static str> {
    // Accept both "opencode-deepseek-v4.1-flash-1214" and the bare model id.
    let bare = normalized
        .strip_prefix("opencode-go-")
        .or_else(|| normalized.strip_prefix("opencode-"))
        .unwrap_or(normalized);
    match normalized {
        "opencode" => Some("deepseek-flash"),
        "opencode-fast" => Some("deepseek-flash-fast"),
        _ => match bare {
            "qwen" | "qwen3.5" | "qwen3.5-4b" => Some("qwen"),
            "gemma" | "gemma4" | "gemma4-e4b" => Some("gemma"),
            "phi" | "phi4-mini" | "phi4-mini-3.8b-q4-k-m" => Some("phi"),
            "deepseek-flash"
            | "flash"
            | "deepseek-v4.1-flash"
            | "deepseek-v4.1-flash-1214"
            | "deepseek-v1-flash"
            | "deepseek-v1-flash-1214" => Some("deepseek-flash"),
            "deepseek-flash-fast"
            | "flash-fast"
            | "deepseek-v4.1-flash-fast"
            | "deepseek-v4.1-flash-1214-fast"
            | "deepseek-v1-flash-fast"
            | "deepseek-v1-flash-1214-fast" => Some("deepseek-flash-fast"),
            _ => None,
        },
    }
}

pub fn find_model_preset(name: &str) -> Option<&'static ModelPreset> {
    let normalized = normalize_name(name);
    if let Some(preset) = MODEL_PRESETS.iter().find(|preset| preset.id == normalized) {
        return Some(preset);
    }
    for preset in MODEL_PRESETS {
        let full = normalize_name(&format!("{}/{}", preset.provider.slug(), preset.model));
        if normalized == full {
            return Some(preset);
        }
    }
    if let Some(id) = canonical_alias(&normalized) {
        if let Some(preset) = MODEL_PRESETS.iter().find(|preset| preset.id == id) {
            return Some(preset);
        }
    }
    MODEL_PRESETS
        .iter()
        .find(|preset| normalize_name(preset.model) == normalized)
}

pub fn resolve_model_preset(name: &str) -> Result<&'static ModelPreset> {
    let normalized = normalize_name(name);
    if matches!(normalized.as_str(), "spark" | "spark-x2.5") {
        bail!("Spark-X2.5 is listed in Ollama's registry but its runtime architecture is not supported by the installed Ollama server");
    }
    find_model_preset(name).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown model `{}`. Use a built-in preset id (for example qwen, gemma, phi, custom, deepseek-flash-fast or sarvam/gemma4), or configure the custom provider and pass its model id with ANN_BASE_URL + ANN_MODEL",
            name.trim()
        )
    })
}

pub fn models_for_provider(provider: PresetProvider) -> Vec<&'static str> {
    MODEL_PRESETS
        .iter()
        .filter(|preset| preset.provider == provider)
        .map(|preset| preset.model)
        .collect()
}

/// Vendor-neutral default: a local Ollama model works without a hosted account.
pub fn resolve_default_model() -> &'static ModelPreset {
    resolve_model_preset("qwen").expect("default preset exists")
}

impl ModelPreset {
    /// The `vendor:model` spec handed to the desktop runtime. For the custom
    /// preset, callers should use `Config::model_spec()` so the configured model
    /// id is included.
    pub fn freefall_provider_spec(&self) -> String {
        match self.provider {
            PresetProvider::Ollama => format!("ollama:{}", self.model),
            PresetProvider::Custom => "openai-compatible:custom".into(),
            _ => format!("openai-compatible:{}", self.bridge_model_id()),
        }
    }

    /// Model name sent by the desktop runtime to the local loopback gateway.
    pub fn bridge_model_id(&self) -> String {
        match self.provider {
            PresetProvider::Ollama => self.model.to_string(),
            PresetProvider::Custom => "custom".to_string(),
            _ => format!("{}/{}", self.provider.slug(), self.model),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_deepseek_and_local_aliases() {
        assert_eq!(
            find_model_preset("DeepSeek V4.1 Flash 1214 Fast")
                .unwrap()
                .model,
            "deepseek-v4.1-flash-fast"
        );
        assert_eq!(
            find_model_preset("DeepSeek V4.1 Flash 1214").unwrap().model,
            "deepseek-v4.1-flash"
        );
        assert_eq!(
            find_model_preset("deepseek-v1-flash-1214").unwrap().id,
            "deepseek-flash"
        );
        assert_eq!(
            find_model_preset("opencode-go/deepseek-v4.1-flash-fast")
                .unwrap()
                .id,
            "deepseek-flash-fast"
        );
        assert_eq!(find_model_preset("qwen").unwrap().model, "qwen3.5:4b");
        assert_eq!(find_model_preset("gemma4:e4b").unwrap().id, "gemma");
        assert!(resolve_model_preset("missing").is_err());
    }

    #[test]
    fn exposes_built_in_presets_and_custom_provider() {
        assert!(find_model_preset("custom").is_some());
        assert_eq!(
            find_model_preset("opencode-go/gpt-6-luna").unwrap().model,
            "gpt-6-luna"
        );
        assert_eq!(
            find_model_preset("opencode/big-pickle").unwrap().provider,
            PresetProvider::OpenCode
        );
        let sarvam = find_model_preset("sarvam/gemma4").unwrap();
        assert_eq!(sarvam.provider, PresetProvider::Sarvam);
        assert_eq!(sarvam.bridge_model_id(), "sarvam/gemma4");
        assert_eq!(
            find_model_preset("qwen3:0.6b").unwrap().provider,
            PresetProvider::Ollama
        );
        assert_eq!(models_for_provider(PresetProvider::OpenCodeGo).len(), 34);
        assert_eq!(models_for_provider(PresetProvider::OpenCode).len(), 9);
        assert_eq!(models_for_provider(PresetProvider::Sarvam).len(), 9);
        assert_eq!(models_for_provider(PresetProvider::Ollama).len(), 4);
    }

    #[test]
    fn the_default_model_is_vendor_neutral_local() {
        assert_eq!(resolve_default_model().id, "qwen");
        assert_eq!(crate::config::Config::default().model, "qwen");
    }

    #[test]
    fn builds_freefall_provider_specs() {
        let fast = resolve_model_preset("deepseek-flash-fast").unwrap();
        assert_eq!(
            fast.freefall_provider_spec(),
            "openai-compatible:opencode-go/deepseek-v4.1-flash-fast"
        );
        assert_eq!(
            fast.bridge_model_id(),
            "opencode-go/deepseek-v4.1-flash-fast"
        );
        let qwen = resolve_model_preset("qwen").unwrap();
        assert_eq!(qwen.freefall_provider_spec(), "ollama:qwen3.5:4b");
        let opencode = resolve_model_preset("opencode/big-pickle").unwrap();
        assert_eq!(
            opencode.freefall_provider_spec(),
            "openai-compatible:opencode/big-pickle"
        );
        let sarvam = resolve_model_preset("sarvam/gemma4").unwrap();
        assert_eq!(
            sarvam.freefall_provider_spec(),
            "openai-compatible:sarvam/gemma4"
        );
        let go_models = models_for_provider(PresetProvider::OpenCodeGo);
        assert!(go_models.contains(&"deepseek-v4.1-flash-fast"));
        assert!(go_models.contains(&"deepseek-v4.1-flash"));
        assert!(go_models.contains(&"gpt-6-luna"));
    }
}
