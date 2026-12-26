//! Configuration: defaults <- config JSON <- environment, persisted under
//! `~/.config/ann-voice-agent/config.json` (or `ANN_CONFIG`). Existing configs
//! in `~/.config/freefall-ui/config.json` or `FREEFALL_UI_CONFIG` still load.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::model_presets::{find_model_preset, resolve_default_model};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WhisperConfig {
    pub binary: PathBuf,
    pub model: PathBuf,
    pub vad_model: PathBuf,
    pub language: String,
    pub threads: u32,
    /// Optional already-running Whisper server, e.g. `http://127.0.0.1:8178/v1`.
    pub url: Option<String>,
    pub auto_start: bool,
}

impl Default for WhisperConfig {
    fn default() -> Self {
        let home = home_dir();
        Self {
            binary: home
                .join(".local/opt/openwhispr/squashfs-root/resources/bin/whisper-server-linux-x64"),
            model: home.join(".cache/openwhispr/whisper-models/ggml-small.bin"),
            vad_model: home.join(
                ".local/opt/openwhispr/squashfs-root/resources/bin/whisper-vad/ggml-silero-v5.1.2.bin",
            ),
            language: "en".into(),
            threads: 4,
            url: None,
            auto_start: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeBackend {
    /// Freefall-compatible brain and Linux client (default adapter).
    #[default]
    Freefall,
    /// Any executable that accepts the runtime contract documented in README.
    Command,
}

impl RuntimeBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeBackend::Freefall => "freefall",
            RuntimeBackend::Command => "command",
        }
    }
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "freefall" | "" => Ok(Self::Freefall),
            "command" | "custom" | "exec" => Ok(Self::Command),
            other => bail!("unknown runtime backend `{other}` (use freefall or command)"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopRuntime {
    /// Runtime adapter: `freefall` (default) or `command`.
    pub backend: RuntimeBackend,
    /// Executable used by the generic `command` backend. It receives configured
    /// `args` followed by the task prompt, plus `ANN_RUNTIME_*` environment.
    pub command: Option<PathBuf>,
    /// Extra arguments placed before the prompt for the `command` backend.
    pub args: Vec<String>,
    /// Freefall adapter: extracted AppImage entry point.
    pub apprun: Option<PathBuf>,
    /// Freefall adapter: optional wrapper script used for diagnostics.
    pub wrapper: Option<PathBuf>,
    /// Extra environment variables forwarded to the runtime.
    pub env: std::collections::BTreeMap<String, String>,
    /// Width cap sent to Freefall's Linux client for screenshots.
    pub max_width: u32,
}

impl Default for DesktopRuntime {
    fn default() -> Self {
        let home = home_dir();
        let apprun = home.join(".local/opt/freefall/squashfs-root/AppRun");
        let wrapper = home.join(".local/bin/freefall");
        Self {
            backend: RuntimeBackend::Freefall,
            command: None,
            args: Vec::new(),
            apprun: apprun.is_file().then_some(apprun),
            wrapper: wrapper.is_file().then_some(wrapper),
            env: Default::default(),
            max_width: 1280,
        }
    }
}

/// User-supplied OpenAI-compatible provider used by the `custom` model preset.
/// Environment variables `ANN_BASE_URL`, `ANN_MODEL`, `ANN_API_KEY` override
/// the corresponding fields for the current process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub timeout_secs: u64,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            label: "Custom provider".into(),
            base_url: String::new(),
            model: String::new(),
            api_key: None,
            timeout_secs: 180,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Model preset id (`custom`, `qwen`, `gemma`, `phi`, ...).
    pub model: String,
    /// Desktop mode: `dry-run`, `guide`, `background` (needs `private_app`)
    /// or `drive`, which is only for the running app and never saved.
    pub mode: String,
    /// Target application for background mode (`--private APP`).
    pub private_app: Option<String>,
    /// Use simulated screen/backends (safe offline demo and tests).
    pub fake: bool,
    pub task_timeout_secs: u64,
    pub brain_port: u16,
    pub bridge_port: u16,
    pub recorder: PathBuf,
    pub whisper: WhisperConfig,
    /// Desktop runtime configuration. Canonical JSON key `runtime`; legacy
    /// configs using `freefall` are still accepted.
    #[serde(rename = "runtime", alias = "freefall")]
    pub runtime: DesktopRuntime,
    pub provider: ProviderConfig,
    pub ui: UiConfig,
    /// Override data directory (`sessions.json`, logs, temp brain config).
    pub data_dir: Option<PathBuf>,
    /// Providers for which the user has accepted the screen/text/audio sharing
    /// notice (stored by provider slug; asked again when the provider changes).
    #[serde(default)]
    pub consented_providers: Vec<String>,

    #[serde(skip)]
    pub config_path: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: resolve_default_model().id.into(),
            mode: "dry-run".into(),
            private_app: None,
            fake: false,
            task_timeout_secs: 240,
            brain_port: 8765,
            bridge_port: 18770,
            recorder: PathBuf::from("/usr/bin/pw-record"),
            whisper: WhisperConfig::default(),
            runtime: DesktopRuntime::default(),
            provider: ProviderConfig::default(),
            ui: UiConfig::default(),
            data_dir: None,
            consented_providers: Vec::new(),
            config_path: None,
        }
    }
}

/// Drive mode uses the real mouse and keyboard, after a yes for each request.
pub const DRIVE_MODE: &str = "drive";

pub fn is_mode(mode: &str) -> bool {
    matches!(mode, "dry-run" | "guide" | "background" | DRIVE_MODE)
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
}

pub fn default_config_path() -> PathBuf {
    for key in ["ANN_CONFIG", "FREEFALL_UI_CONFIG"] {
        if let Some(path) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            return PathBuf::from(path);
        }
    }
    let base = xdg_config_home();
    let canonical = base.join("ann-voice-agent").join("config.json");
    let legacy = base.join("freefall-ui").join("config.json");
    if !canonical.exists() && legacy.exists() {
        return legacy;
    }
    canonical
}

pub fn which(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

impl Config {
    pub fn load(explicit: Option<&Path>) -> Result<Self> {
        let path = match explicit {
            Some(p) => p.to_path_buf(),
            None => default_config_path(),
        };
        let mut cfg = if path.is_file() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading config {}", path.display()))?;
            serde_json::from_str(&text)
                .with_context(|| format!("parsing config {}", path.display()))?
        } else {
            Self::default()
        };
        cfg.config_path = Some(path);
        cfg.apply_env();
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn config_file_path(&self) -> PathBuf {
        self.config_path.clone().unwrap_or_else(default_config_path)
    }

    pub fn save(&self) -> Result<PathBuf> {
        let path = self.config_file_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut clean = self.clone();
        clean.config_path = None;
        // Using the real mouse and keyboard is a choice for now, not a default.
        if clean.mode == DRIVE_MODE {
            clean.mode = "dry-run".into();
        }
        let body = serde_json::to_string_pretty(&clean)?;
        atomic_write(&path, &body)?;
        Ok(path)
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone().unwrap_or_else(|| {
            let base = xdg_data_home();
            let canonical = base.join("ann-voice-agent");
            let legacy = base.join("freefall-ui");
            if !canonical.exists() && legacy.exists() {
                legacy
            } else {
                canonical
            }
        })
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir().join("logs")
    }

    pub fn ensure_data_dirs(&self) -> Result<()> {
        let data = self.data_dir();
        std::fs::create_dir_all(self.logs_dir())
            .with_context(|| format!("creating {}", self.logs_dir().display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700));
            let _ =
                std::fs::set_permissions(self.logs_dir(), std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    pub fn has_provider_consent(&self, provider: &crate::model_presets::PresetProvider) -> bool {
        self.consented_providers
            .iter()
            .any(|p| p == provider.slug())
    }

    pub fn grant_provider_consent(&mut self, provider: &crate::model_presets::PresetProvider) {
        if !self.has_provider_consent(provider) {
            self.consented_providers.push(provider.slug().to_string());
        }
    }

    pub fn selected_model(&self) -> &'static crate::model_presets::ModelPreset {
        find_model_preset(&self.model).unwrap_or_else(resolve_default_model)
    }

    pub fn selected_model_id(&self) -> &'static str {
        self.selected_model().id
    }

    /// Human-readable label for the active model or custom provider.
    pub fn model_label(&self) -> String {
        let preset = self.selected_model();
        if preset.provider == crate::model_presets::PresetProvider::Custom {
            let label = self.provider.label.trim();
            let model = self.provider.model.trim();
            if label.is_empty() || label == "Custom provider" {
                if model.is_empty() {
                    "Custom provider".into()
                } else {
                    format!("Custom · {model}")
                }
            } else {
                label.to_string()
            }
        } else {
            preset.label.to_string()
        }
    }

    /// OpenAI-compatible provider endpoint for the active selection.
    pub fn provider_base_url(&self) -> String {
        let preset = self.selected_model();
        if preset.provider == crate::model_presets::PresetProvider::Custom {
            self.provider.base_url.trim().to_string()
        } else {
            preset.base_url.to_string()
        }
    }

    /// `vendor:model` spec handed to the desktop runtime.
    pub fn model_spec(&self) -> String {
        let preset = self.selected_model();
        if preset.provider == crate::model_presets::PresetProvider::Custom {
            format!("openai-compatible:custom/{}", self.provider.model.trim())
        } else {
            preset.provider_spec()
        }
    }

    /// Whether the active selection talks to the local loopback model gateway.
    pub fn uses_bridge(&self) -> bool {
        self.selected_model().provider.uses_bridge()
    }

    pub fn apply_env(&mut self) {
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let env_base = env("ANN_BASE_URL").or_else(|| env("FREEFALL_UI_BASE_URL"));
        let env_model = env("ANN_MODEL").or_else(|| env("FREEFALL_UI_MODEL"));
        let env_key = env("ANN_API_KEY").or_else(|| env("FREEFALL_UI_API_KEY"));
        if let Some(v) = env_base.as_ref() {
            self.provider.base_url = v.clone();
            self.model = "custom".into();
        }
        if let Some(v) = env_model {
            if env_base.is_some() || !self.provider.base_url.trim().is_empty() {
                self.provider.model = v;
                self.model = "custom".into();
            } else if let Some(preset) = find_model_preset(&v) {
                self.model = preset.id.into();
            } else {
                self.provider.model = v;
                self.model = "custom".into();
            }
        }
        if let Some(v) = env_key {
            self.provider.api_key = Some(v);
        }
        if let Some(v) = env("ANN_MODE").or_else(|| env("FREEFALL_UI_MODE")) {
            self.mode = v;
        }
        if let Some(v) = env("ANN_PRIVATE_APP").or_else(|| env("FREEFALL_UI_PRIVATE")) {
            self.private_app = Some(v);
        }
        if let Some(v) = env("ANN_FAKE").or_else(|| env("FREEFALL_UI_FAKE")) {
            self.fake = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Some(v) = env("ANN_DATA_DIR").or_else(|| env("FREEFALL_UI_DATA_DIR")) {
            self.data_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = env("ANN_RUNTIME_BACKEND") {
            if let Ok(backend) = RuntimeBackend::parse(&v) {
                self.runtime.backend = backend;
            }
        }
        if let Some(v) = env("ANN_RUNTIME_COMMAND") {
            self.runtime.command = Some(PathBuf::from(v));
        }
        if let Some(v) = env("ANN_RUNTIME_APPRUN").or_else(|| env("FREEFALL_UI_APPRUN")) {
            self.runtime.apprun = Some(PathBuf::from(v));
        }
        if let Some(v) = env("ANN_WHISPER_BIN").or_else(|| env("FREEFALL_UI_WHISPER_BIN")) {
            self.whisper.binary = PathBuf::from(v);
        }
        if let Some(v) = env("ANN_WHISPER_MODEL").or_else(|| env("FREEFALL_UI_WHISPER_MODEL")) {
            self.whisper.model = PathBuf::from(v);
        }
        if let Some(v) = env("ANN_WHISPER_URL").or_else(|| env("FREEFALL_UI_WHISPER_URL")) {
            self.whisper.url = Some(v);
        }
        if let Some(v) = env("ANN_BRAIN_PORT")
            .or_else(|| env("FREEFALL_UI_BRAIN_PORT"))
            .and_then(|v| v.parse().ok())
        {
            self.brain_port = v;
        }
        if let Some(v) = env("ANN_BRIDGE_PORT")
            .or_else(|| env("FREEFALL_UI_BRIDGE_PORT"))
            .and_then(|v| v.parse().ok())
        {
            self.bridge_port = v;
        }
    }

    pub fn validate(&self) -> Result<()> {
        let Some(preset) = find_model_preset(&self.model) else {
            bail!(
                "unknown model `{}`; run `flashfreefall models` for the available presets",
                self.model
            );
        };
        if preset.provider == crate::model_presets::PresetProvider::Custom {
            if self.provider.base_url.trim().is_empty() {
                bail!(
                    "the custom provider needs a base URL. Set provider.base_url, `ANN_BASE_URL`, or UI Settings → Model provider"
                );
            }
            if self.provider.model.trim().is_empty() {
                bail!(
                    "the custom provider needs a model id. Set provider.model, `ANN_MODEL`, or UI Settings → Model provider"
                );
            }
        }
        if !is_mode(&self.mode) {
            bail!(
                "invalid mode `{}`; expected dry-run, guide, background or drive",
                self.mode
            );
        }
        if self.mode == "background"
            && self
                .private_app
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            // Allowed in config so users can switch mode before entering an app,
            // but the task runner will refuse it with a clear message.
        }
        if self.task_timeout_secs < 10 {
            bail!("task_timeout_secs must be at least 10");
        }
        if self.runtime.backend == RuntimeBackend::Command
            && self
                .runtime
                .command
                .as_ref()
                .map(|p| p.as_os_str().is_empty())
                .unwrap_or(true)
        {
            bail!("the command runtime backend needs runtime.command");
        }
        Ok(())
    }

    pub fn set_model(&mut self, name: &str) -> Result<()> {
        if let Some(preset) = find_model_preset(name) {
            self.model = preset.id.into();
            return Ok(());
        }
        // Any unrecognised non-empty name is treated as a custom-provider model
        // id; validation then requires provider.base_url to be configured.
        let raw = name.trim();
        if raw.is_empty() {
            bail!("model name cannot be empty");
        }
        self.provider.model = raw.to_string();
        self.model = "custom".into();
        Ok(())
    }

    /// Set one configuration key from the CLI (`config set`).
    pub fn set_key(&mut self, key: &str, value: &str) -> Result<()> {
        let key = key.replace('-', "_");
        match key.as_str() {
            "model" => self.set_model(value)?,
            "mode" => {
                let mode = value.trim().to_ascii_lowercase();
                if !matches!(mode.as_str(), "dry-run" | "guide" | "background") {
                    bail!("mode must be dry-run, guide or background (drive is chosen for each session and never saved)");
                }
                self.mode = mode;
            }
            "private_app" | "private" => {
                self.private_app = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.trim().to_string())
                };
            }
            "fake" => self.fake = parse_bool(value)?,
            "task_timeout_secs" | "timeout" => {
                self.task_timeout_secs = value.parse().context("timeout must be an integer")?;
            }
            "brain_port" => {
                self.brain_port = value.parse().context("brain_port must be 1-65535")?
            }
            "bridge_port" => {
                self.bridge_port = value.parse().context("bridge_port must be 1-65535")?
            }
            "recorder" => self.recorder = PathBuf::from(value),
            "whisper.binary" => self.whisper.binary = PathBuf::from(value),
            "whisper.model" => self.whisper.model = PathBuf::from(value),
            "whisper.vad_model" => self.whisper.vad_model = PathBuf::from(value),
            "whisper.language" => self.whisper.language = value.to_string(),
            "whisper.url" => {
                self.whisper.url = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.trim().to_string())
                };
            }
            "runtime.backend" | "backend" => {
                self.runtime.backend = RuntimeBackend::parse(value)?;
            }
            "runtime.command" | "command" => {
                self.runtime.command = if value.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value.trim()))
                };
            }
            "runtime.args" | "args" => {
                self.runtime.args = value
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
            }
            "runtime.apprun" | "freefall.apprun" | "apprun" => {
                self.runtime.apprun = Some(PathBuf::from(value));
            }
            "provider.base_url" | "base_url" => {
                self.provider.base_url = value.trim().to_string();
            }
            "provider.model" | "provider_model" => {
                self.provider.model = value.trim().to_string();
                self.model = "custom".into();
            }
            "provider.label" | "provider_label" => {
                self.provider.label = value.trim().to_string();
            }
            "provider.api_key" | "api_key" => {
                self.provider.api_key = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.trim().to_string())
                };
            }
            "provider.timeout_secs" => {
                self.provider.timeout_secs = value
                    .parse()
                    .context("provider timeout must be an integer")?;
            }
            "theme" => self.ui.theme = value.to_string(),
            other => bail!(
                "unknown config key `{other}`. Try model, mode, private_app, fake, timeout, \
                 brain_port, bridge_port, recorder, whisper.binary, whisper.model, theme, \
                 runtime.backend, runtime.command, runtime.args, provider.base_url, provider.model, provider.api_key"
            ),
        }
        self.validate()
    }
}

fn parse_bool(raw: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => bail!("expected a boolean (true/false)"),
    }
}

/// Make a spawned child receive SIGTERM if the parent process dies abruptly
/// (for example force-close or SIGKILL), so Whisper/brain/client never linger.
pub fn set_parent_death_signal(cmd: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl(PR_SET_PDEATHSIG) is async-signal-safe and allowed
        // between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cmd;
    }
}

/// Spawn a child from one permanent thread. Linux ties PR_SET_PDEATHSIG to the
/// *thread* that spawned the child, so long-lived helpers must not be started
/// from a short-lived worker thread.
pub fn spawn_long_lived(cmd: std::process::Command) -> std::io::Result<std::process::Child> {
    use std::sync::{mpsc, Mutex, OnceLock};
    type Job = (
        std::process::Command,
        mpsc::Sender<std::io::Result<std::process::Child>>,
    );
    static SPAWNER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    let spawner = SPAWNER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for (mut cmd, reply) in rx {
                let _ = reply.send(cmd.spawn());
            }
        });
        Mutex::new(tx)
    });
    let (tx, rx) = mpsc::channel();
    let gone = || std::io::Error::other("process spawner stopped");
    spawner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .send((cmd, tx))
        .map_err(|_| gone())?;
    rx.recv().map_err(|_| gone())?
}

pub fn atomic_write(path: &Path, body: &str) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("path has no parent: {}", path.display()))?;
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4()
    ));
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all().ok();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .ok()
            .map(|m| m.permissions().mode() & 0o777)
            .filter(|m| *m & 0o077 == 0)
            .unwrap_or(0o600);
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_keys_and_validate() {
        let mut cfg = Config::default();
        cfg.set_key("model", "deepseek-flash").unwrap();
        assert_eq!(cfg.model, "deepseek-flash");
        cfg.set_key("mode", "background").unwrap();
        cfg.set_key("private", "firefox").unwrap();
        assert_eq!(cfg.private_app.as_deref(), Some("firefox"));
        cfg.set_key("fake", "yes").unwrap();
        assert!(cfg.fake);
        assert!(cfg.set_key("mode", "drive").is_err());
        assert!(cfg.set_key("model", "nope").is_err());
    }

    #[test]
    fn long_lived_spawn_survives_short_spawning_thread() {
        let mut cmd = std::process::Command::new("sleep");
        set_parent_death_signal(&mut cmd);
        cmd.arg("5");
        let child = std::thread::spawn(move || spawn_long_lived(cmd))
            .join()
            .unwrap()
            .unwrap();
        let mut child = child;
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(
            child.try_wait().unwrap().is_none(),
            "child died when its spawning thread ended"
        );
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn drive_mode_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let cfg = Config {
            config_path: Some(path.clone()),
            mode: DRIVE_MODE.into(),
            ..Config::default()
        };
        cfg.validate().unwrap();
        cfg.save().unwrap();
        assert_eq!(Config::load(Some(&path)).unwrap().mode, "dry-run");
    }

    #[test]
    fn custom_provider_accepts_any_openai_compatible_endpoint() {
        let mut cfg = Config::default();
        assert_eq!(cfg.selected_model_id(), "qwen");
        assert_eq!(cfg.model_spec(), "ollama:qwen3.5:4b");
        // Unknown model ids become the custom provider model and need a base URL.
        cfg.set_model("vendor/model-x").unwrap();
        assert_eq!(cfg.model, "custom");
        assert!(cfg.validate().is_err());
        cfg.provider.base_url = "https://provider.example/v1".into();
        cfg.validate().unwrap();
        assert_eq!(cfg.provider.model, "vendor/model-x");
        assert_eq!(cfg.model_spec(), "openai-compatible:custom/vendor/model-x");
        assert!(cfg.uses_bridge());
        assert!(cfg.model_label().contains("vendor/model-x"));
    }

    #[test]
    fn command_runtime_backend_validates_and_accepts_keys() {
        let mut invalid = Config::default();
        invalid.runtime.backend = RuntimeBackend::Command;
        assert!(
            invalid.validate().is_err(),
            "command backend needs a command"
        );

        let mut cfg = Config::default();
        cfg.set_key("runtime.command", "/bin/echo").unwrap();
        cfg.set_key("runtime.args", "hello world").unwrap();
        cfg.set_key("runtime.backend", "command").unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.runtime.backend, RuntimeBackend::Command);
        assert_eq!(cfg.runtime.args, vec!["hello", "world"]);
        assert_eq!(
            cfg.runtime.command.as_deref(),
            Some(std::path::Path::new("/bin/echo"))
        );
    }

    #[test]
    fn legacy_freefall_config_field_loads_as_runtime_and_saves_canonical() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.json");
        std::fs::write(
            &path,
            r#"{"freefall":{"backend":"command","command":"/bin/true","args":["task"]}}"#,
        )
        .unwrap();
        let cfg = Config::load(Some(&path)).unwrap();
        assert_eq!(cfg.runtime.backend, RuntimeBackend::Command);
        assert_eq!(cfg.runtime.args, vec!["task"]);
        cfg.save().unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(saved.get("runtime").is_some());
        assert!(saved.get("freefall").is_none());
    }

    #[test]
    fn config_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = Config::default();
        cfg.config_path = Some(path.clone());
        cfg.model = "deepseek-flash".into();
        cfg.private_app = Some("gtk3-demo".into());
        cfg.save().unwrap();
        let loaded = Config::load(Some(&path)).unwrap();
        assert_eq!(loaded.model, "deepseek-flash");
        assert_eq!(loaded.private_app.as_deref(), Some("gtk3-demo"));
    }
}
