//! Desktop task orchestration: a managed vendor-neutral loopback model gateway,
//! a configurable desktop runtime (Freefall adapter or any command backend), and
//! one run per voice/text task. The same engine is shared by the CLI and UI.

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};

use crate::bridge::{BridgeInfo, BridgeServer};
use crate::config::{home_dir, Config, RuntimeBackend, DRIVE_MODE};
use crate::model_presets::{find_model_preset, PresetProvider};
use crate::voice::{transcribe_wav_file, Recording, WhisperServer};

#[derive(Debug, Clone)]
pub struct TaskOptions {
    pub model_id: String,
    pub mode: String,
    pub private_app: Option<String>,
    pub fake: bool,
    /// The user allowed this one request to use the real mouse and keyboard.
    /// Only Drive mode reads it.
    pub allow_control: bool,
}

impl TaskOptions {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            model_id: cfg.selected_model_id().to_string(),
            mode: cfg.mode.clone(),
            private_app: cfg.private_app.clone(),
            fake: cfg.fake,
            allow_control: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum TaskEvent {
    Stage(String),
    Line(String),
}

#[derive(Debug, Clone, Default)]
pub struct TaskResult {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub cancelled: bool,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub lines: Vec<String>,
}

struct BrainHandle {
    child: Child,
    port: u16,
    model_id: String,
    /// Started with the limits of a Drive run.
    drive: bool,
    socket_path: PathBuf,
    owner: String,
}

impl BrainHandle {
    fn stop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

impl Drop for BrainHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Engine {
    config: Mutex<Config>,
    bridge: Mutex<Option<BridgeServer>>,
    bridge_error: Mutex<Option<String>>,
    whisper: Mutex<Option<Arc<Mutex<WhisperServer>>>>,
    whisper_error: Mutex<Option<String>>,
    whisper_start: Mutex<()>,
    brain: Mutex<Option<BrainHandle>>,
    brain_start: Mutex<()>,
    cancel: Arc<AtomicBool>,
    task_running: Arc<AtomicBool>,
}

// Use a private per-user folder. A concurrent CLI must never erase a
// recording that the desktop app is still writing or transcribing.
fn recordings_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("freefall-recordings-{}", unsafe {
            libc::geteuid()
        }));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(anyhow!("Unsafe recording directory"));
    }
    Ok(dir)
}

/// The mode saved for requests this app carried out itself.
pub const DIRECT_MODE: &str = "direct";
pub const SIMULATED_LABEL: &str = "Simulated - nothing was changed";
/// Shown when the desktop runtime ends without a message of its own.
const NO_MESSAGE: &str = "Finished without a message.";

/// Accepted and refused actions in a client log (`c_0001 ok=true`).
pub fn action_counts(lines: &[String]) -> (usize, usize) {
    let mut counts = (0, 0);
    for line in lines.iter().filter(|l| l.starts_with("c_")) {
        match line.split_whitespace().nth(1) {
            Some("ok=true") => counts.0 += 1,
            Some("ok=false") => counts.1 += 1,
            _ => {}
        }
    }
    counts
}

/// Why the Freefall adapter refused, in plain words, for a run where every action was
/// refused; `None` when at least one ran or there were none.
fn all_refused(lines: &[String]) -> Option<String> {
    if !matches!(action_counts(lines), (0, 1..)) {
        return None;
    }
    let line = lines
        .iter()
        .find(|l| l.starts_with("c_") && l.contains("ok=false"))?;
    let reason = line.split_once("ok=false")?.1.trim();
    let plain = if reason.contains("user holds a modifier") {
        "You were holding Shift, Ctrl, Alt or the Super key. Let go of it and try again."
    } else if reason.contains("cannot open apps") || reason.contains("off_target_app") {
        "Background mode cannot open apps or websites. Ask only to open them, for example \"open gmail\"."
    } else if reason.contains("background_unsupported") {
        "Background mode can only press or fill labelled controls in one open app. It cannot move the mouse or press keys."
    } else if reason.is_empty() {
        "The desktop runtime refused every action."
    } else {
        return Some(format!(
            "Nothing was done. The desktop runtime refused every action: {reason}"
        ));
    };
    Some(format!("Nothing was done. {plain}"))
}

/// Why the Freefall adapter gave up on a task, in plain words; `None` when it did not say.
fn why_stopped(lines: &[String]) -> Option<String> {
    let said = lines
        .iter()
        .rev()
        .find_map(|l| l.split_once("Task stopped: "))
        .map(|(_, why)| why.trim())?;
    let refused = lines
        .iter()
        .rev()
        .filter(|l| l.starts_with("c_"))
        .find_map(|l| l.split_once("ok=false"))
        .map(|(_, code)| code.trim())
        .unwrap_or("");
    // A step the safety check wanted confirmed, and what came of it.
    for (note, why) in [
        ("log: confirm refused: ", "You stopped it at this step"),
        (
            "log: confirm unanswered: ",
            "The desktop runtime asked about this step in a notification and got no answer within a minute",
        ),
        (
            "log: confirm false: ",
            "The desktop runtime stopped before this step, because it needed your yes and could not ask",
        ),
    ] {
        if let Some(step) = lines.iter().rev().find_map(|l| l.strip_prefix(note)) {
            let step: String = step.chars().take(200).collect();
            return Some(format!("{why}: {step}."));
        }
    }
    let why = if refused.contains("no_frame_mapping") {
        "the AI answered too late, about a screen that is no longer available. Update the desktop runtime, then try again"
    } else if refused.contains("open_not_found") {
        "it could not find the app or page it wanted to open"
    } else if refused.contains("user holds a modifier") {
        "you were holding Shift, Ctrl, Alt or the Super key"
    } else if said.starts_with("command failed or denied") {
        if refused.is_empty() {
            "one step was not allowed. It may need you to do that step yourself"
        } else {
            return Some(format!(
                "Desktop runtime stopped: one step did not work ({refused})."
            ));
        }
    } else {
        return Some(format!("Desktop runtime stopped: {said}."));
    };
    Some(format!("Desktop runtime stopped: {why}."))
}

/// Whether a request asks for something to be done on the computer, rather
/// than only answered. A wrong yes costs one question, a wrong no a plan
/// nobody asked for, so any such word counts.
pub fn wants_action(prompt: &str) -> bool {
    const DOING: &[&str] = &[
        "add", "apply", "book", "buy", "cancel", "change", "check", "click", "close", "copy",
        "create", "delete", "download", "drag", "edit", "fill", "find", "go", "install", "launch",
        "log", "look", "make", "message", "move", "open", "paste", "play", "post", "press", "put",
        "remove", "rename", "reply", "run", "save", "scroll", "search", "select", "send", "set",
        "sign", "start", "stop", "submit", "switch", "turn", "type", "upload", "use", "visit",
        "write",
    ];
    let text = prompt.trim().to_lowercase();
    let mut words = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .peekable();
    // "what is on my screen?", "how do I open a file?" want an answer.
    let asks = matches!(
        words.peek().copied(),
        Some("what" | "what's" | "how" | "why" | "who" | "when" | "where" | "which" | "explain")
    ) && !text.contains(['.', ',', '\n']);
    !asks && words.any(|w| DOING.contains(&w))
}

/// Remove recordings whose app has ended.
fn cleanup_recordings() {
    let Ok(dir) = recordings_dir() else { return };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let file = e.file_name();
            let Some((pid, id)) = file
                .to_str()
                .and_then(|n| n.strip_prefix("speech-"))
                .and_then(|n| n.strip_suffix(".wav"))
                .and_then(|n| n.split_once('-'))
            else {
                continue;
            };
            if let Ok(pid) = pid.parse::<u32>() {
                if uuid::Uuid::parse_str(id).is_ok()
                    && Path::new("/proc").is_dir()
                    && matches!(std::fs::metadata(format!("/proc/{pid}")),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
                {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

impl Engine {
    pub fn new(config: Config) -> Self {
        cleanup_recordings();
        Self {
            config: Mutex::new(config),
            bridge: Mutex::new(None),
            bridge_error: Mutex::new(None),
            whisper: Mutex::new(None),
            whisper_error: Mutex::new(None),
            whisper_start: Mutex::new(()),
            brain: Mutex::new(None),
            brain_start: Mutex::new(()),
            cancel: Arc::new(AtomicBool::new(false)),
            task_running: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn config(&self) -> Config {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Paid model requests sent through the bridge since it started.
    fn model_calls(&self) -> u64 {
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, BridgeServer::calls)
    }

    /// Append one line to `logs/app.log`.
    pub fn log(&self, area: &str, message: &str) {
        crate::applog::log(&self.config().logs_dir(), area, message);
    }

    pub fn update_config(&self, cfg: Config) {
        let old = {
            let mut guard = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let old = guard.clone();
            *guard = cfg;
            old
        };
        let new = self.config();
        if old.bridge_port != new.bridge_port
            || old.provider.label != new.provider.label
            || old.provider.base_url != new.provider.base_url
            || old.provider.model != new.provider.model
            || old.provider.api_key != new.provider.api_key
            || old.provider.timeout_secs != new.provider.timeout_secs
        {
            self.stop_bridge();
            self.stop_brain();
        }
        if old.runtime.backend != new.runtime.backend
            || old.runtime.command != new.runtime.command
            || old.runtime.args != new.runtime.args
            || old.runtime.apprun != new.runtime.apprun
            || old.runtime.wrapper != new.runtime.wrapper
            || old.runtime.max_width != new.runtime.max_width
            || old.runtime.env != new.runtime.env
        {
            self.stop_brain();
        }
        if old.whisper.binary != new.whisper.binary
            || old.whisper.model != new.whisper.model
            || old.whisper.vad_model != new.whisper.vad_model
            || old.whisper.threads != new.whisper.threads
            || old.whisper.url != new.whisper.url
        {
            self.stop_whisper();
        }
    }

    pub fn bridge_status(&self) -> Option<BridgeInfo> {
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|b| b.info().clone())
    }

    pub fn bridge_error(&self) -> Option<String> {
        self.bridge_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Start (or reuse) the local vendor-neutral model gateway.
    pub fn ensure_bridge(&self) -> Result<BridgeInfo> {
        {
            let guard = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bridge) = guard.as_ref() {
                if bridge.healthy() {
                    return Ok(bridge.info().clone());
                }
            }
        }
        let cfg = self.config();
        self.stop_bridge();
        match BridgeServer::start(cfg.bridge_port, &cfg) {
            Ok(server) => {
                let info = server.info().clone();
                self.log("bridge", &format!("started on port {}", info.port));
                *self.bridge.lock().unwrap_or_else(|e| e.into_inner()) = Some(server);
                *self.bridge_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                // A new bridge port/token means an old brain points at the wrong endpoint.
                self.stop_brain();
                Ok(info)
            }
            Err(err) => {
                let msg = format!("{err:#}");
                *self.bridge_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
                self.log("bridge", &format!("start failed: {msg}"));
                Err(anyhow!(msg))
            }
        }
    }

    fn stop_bridge(&self) {
        if let Some(server) = self.bridge.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // Drop runs shutdown; explicit drop makes order clear.
            drop(server);
        }
    }

    fn stop_brain(&self) {
        if let Some(mut brain) = self.brain.lock().unwrap_or_else(|e| e.into_inner()).take() {
            brain.stop();
        }
    }

    pub fn whisper_status(&self) -> Option<bool> {
        self.whisper
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|w| w.try_lock().ok().map(|s| s.is_external()))
    }

    pub fn whisper_error(&self) -> Option<String> {
        self.whisper_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Start (or reuse) the local Whisper transcription server.
    pub fn ensure_whisper(&self) -> Result<u16> {
        let _start = self.whisper_start.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut guard = self.whisper.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(server) = guard.as_mut() {
                let mut active = server.lock().unwrap_or_else(|e| e.into_inner());
                if active.is_alive() {
                    return Ok(active.port());
                }
            }
            // Drop a dead server so the next attempt can start a new one.
            if let Some(dead) = guard.take() {
                let how = dead
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .exited()
                    .unwrap_or_else(|| "not reachable".into());
                self.log(
                    "voice",
                    &format!("speech server stopped ({how}); restarting"),
                );
                *self.whisper_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let cfg = self.config();
        match WhisperServer::start(&cfg) {
            Ok(server) => {
                let port = server.port();
                self.log("voice", &format!("speech server ready on port {port}"));
                *self.whisper.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Arc::new(Mutex::new(server)));
                *self.whisper_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Ok(port)
            }
            Err(err) => {
                let msg = format!("{err:#}");
                *self.whisper_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
                self.log("voice", &format!("speech server start failed: {msg}"));
                Err(anyhow!(msg))
            }
        }
    }

    /// Live check for the UI status pill. It never waits: the window calls it
    /// while drawing. A server that ended by itself is dropped and logged.
    pub fn whisper_live_ready(&self) -> bool {
        let mut guard = match self.whisper.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return true, // in use
        };
        let Some(server) = guard.as_ref() else {
            return false;
        };
        let status = match server.try_lock() {
            Ok(mut server) => server.exited(),
            Err(_) => return true, // transcribing
        };
        let Some(status) = status else {
            return true;
        };
        *guard = None;
        drop(guard);
        *self.whisper_error.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(format!("Speech server stopped ({status})"));
        self.log(
            "voice",
            &format!("speech server stopped unexpectedly ({status})"),
        );
        false
    }

    fn stop_whisper(&self) {
        if let Some(server) = self
            .whisper
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            drop(server);
        }
    }

    pub fn start_recording(&self) -> Result<Recording> {
        let cfg = self.config();
        let dir = recordings_dir()?;
        let path = dir.join(format!(
            "speech-{}-{}.wav",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        Recording::start(&cfg, &path)
    }

    pub fn transcribe_file(&self, path: &Path) -> Result<String> {
        let language = self.config().whisper.language;
        for attempt in 0..2 {
            self.ensure_whisper()?;
            let handle = self
                .whisper
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .ok_or_else(|| anyhow!("Whisper server is not ready"))?;
            let mut server = handle.lock().unwrap_or_else(|e| e.into_inner());
            let result = transcribe_wav_file(&server, path, &language);
            if result.is_ok() || attempt == 1 || server.is_external() || server.is_alive() {
                return result;
            }
        }
        unreachable!()
    }

    pub fn stop_task(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_task_running(&self) -> bool {
        self.task_running.load(Ordering::SeqCst)
    }

    /// Returns the provider consent key and display details when a real
    /// (non-fake) run needs the user's one-time screen/text/audio notice.
    pub fn consent_required(&self, opts: &TaskOptions) -> Option<(String, String, String)> {
        if opts.fake {
            return None;
        }
        let preset = find_model_preset(&opts.model_id)?;
        let cfg = self.config();
        if cfg.has_provider_consent(&preset.provider) {
            return None;
        }
        Some((
            preset.provider.slug().to_string(),
            cfg.model_label(),
            cfg.provider_base_url(),
        ))
    }

    /// Run a task through any configured command-based desktop runtime. The
    /// executable receives configured arguments followed by the prompt and
    /// `ANN_RUNTIME_*` environment variables, including the loopback gateway
    /// URL/token when the selected provider uses the local gateway.
    #[allow(clippy::too_many_arguments)]
    fn run_command_task(
        &self,
        cfg: &Config,
        opts: &TaskOptions,
        prompt: &str,
        preset: &crate::model_presets::ModelPreset,
        mode: &str,
        private_app: Option<&str>,
        on_event: &mut dyn FnMut(TaskEvent),
    ) -> TaskResult {
        let mut result = TaskResult::default();
        let Some(command) = cfg
            .runtime
            .command
            .clone()
            .filter(|path| !path.as_os_str().is_empty())
        else {
            result.error =
                Some("Command runtime needs runtime.command or ANN_RUNTIME_COMMAND.".into());
            return result;
        };
        let bridge_info = if preset.provider.uses_bridge() {
            match self.ensure_bridge() {
                Ok(info) => Some(info),
                Err(err) => {
                    result.error = Some(format!("{err:#}"));
                    return result;
                }
            }
        } else {
            None
        };
        if self.cancel.load(Ordering::SeqCst) {
            result.cancelled = true;
            result.error = Some("Cancelled".into());
            return result;
        }
        let timeout_secs = time_limit(cfg, mode == DRIVE_MODE);
        on_event(TaskEvent::Stage(format!(
            "Desktop runtime command: {} (timeout {timeout_secs}s)",
            command.display()
        )));
        let mut cmd = Command::new(&command);
        cmd.args(&cfg.runtime.args);
        cmd.arg(prompt);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in &cfg.runtime.env {
            cmd.env(key, value);
        }
        let provider_model = if preset.provider == PresetProvider::Custom {
            cfg.provider.model.trim()
        } else {
            preset.model
        };
        cmd.env("ANN_RUNTIME_TASK", prompt)
            .env("ANN_RUNTIME_MODE", mode)
            .env("ANN_RUNTIME_MODEL_ID", opts.model_id.as_str())
            .env("ANN_RUNTIME_PROVIDER_SPEC", cfg.model_spec())
            .env("ANN_RUNTIME_PROVIDER_URL", cfg.provider_base_url())
            .env("ANN_RUNTIME_PROVIDER_MODEL", provider_model)
            .env("ANN_RUNTIME_FAKE", if opts.fake { "1" } else { "0" });
        if let Some(app) = private_app {
            cmd.env("ANN_RUNTIME_TARGET", app);
        }
        if let Some(info) = &bridge_info {
            cmd.env("ANN_RUNTIME_GATEWAY_URL", &info.base_url)
                .env("ANN_RUNTIME_GATEWAY_TOKEN", &info.token);
        }
        crate::config::set_parent_death_signal(&mut cmd);
        let mut child = match crate::config::spawn_long_lived(cmd) {
            Ok(child) => child,
            Err(err) => {
                result.error = Some(format!("failed to start desktop runtime: {err}"));
                return result;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let stderr_lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut readers = Vec::new();
        if let Some(out) = stdout {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    match line {
                        Ok(line) => {
                            let _ = tx.send((false, line));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }
        if let Some(err) = stderr {
            let tx = tx.clone();
            let store = stderr_lines.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(err).lines() {
                    match line {
                        Ok(line) => {
                            store
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(line.clone());
                            let _ = tx.send((true, line));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }
        drop(tx);

        let deadline = Instant::now() + Duration::from_secs(timeout_secs + 15);
        let mut exit_status = None;
        let mut killed = false;
        let mut cancelled = false;
        let mut timed_out = false;
        let mut lines = Vec::<String>::new();
        let mut stdout_lines = Vec::<String>::new();
        loop {
            match rx.recv_timeout(Duration::from_millis(80)) {
                Ok((is_err, line)) => {
                    if !is_err {
                        stdout_lines.push(line.clone());
                    }
                    lines.push(line.clone());
                    on_event(TaskEvent::Line(line));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
            if self.cancel.load(Ordering::SeqCst) {
                cancelled = true;
                killed = true;
                stop_client(&mut child, false);
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(err) => {
                    result.error = Some(format!("waiting for desktop runtime failed: {err}"));
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
            if Instant::now() >= deadline {
                timed_out = true;
                killed = true;
                stop_client(&mut child, false);
                break;
            }
        }
        let drain_deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok((is_err, line)) => {
                    if !is_err {
                        stdout_lines.push(line.clone());
                    }
                    lines.push(line.clone());
                    on_event(TaskEvent::Line(line));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= drain_deadline => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        for reader in readers {
            let _ = reader.join();
        }
        result.exit_code = exit_status.and_then(|s| s.code());
        result.cancelled = cancelled;
        result.timed_out = timed_out;
        result.success = !cancelled && !timed_out && !killed && result.exit_code == Some(0);
        result.lines = lines.clone();
        result.summary = extract_summary(&lines).or_else(|| {
            stdout_lines
                .iter()
                .rev()
                .map(|line| line.trim())
                .find(|line| !line.is_empty())
                .map(str::to_string)
        });
        if result.success {
            result.summary.get_or_insert_with(|| NO_MESSAGE.into());
        } else if cancelled {
            result.error = Some("Cancelled".into());
        } else if timed_out {
            result.error = Some(format!("Task timed out after {timeout_secs}s"));
        } else if let Some(why) = why_stopped(&lines).filter(|_| !result.success) {
            result.error = Some(why);
        } else if !result.success {
            let stderr_tail = stderr_lines
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .rev()
                .find(|line| !line.trim().is_empty())
                .cloned();
            let err_line = lines
                .iter()
                .rev()
                .find(|line| line.to_ascii_lowercase().contains("error"))
                .cloned();
            result.error = Some(stderr_tail.or(err_line).unwrap_or_else(|| {
                format!("Desktop runtime exited with code {:?}", result.exit_code)
            }));
        }
        result
    }

    /// `drive`: with the longer limits of a Drive run.
    fn ensure_brain(&self, preset_id: &str, drive: bool) -> Result<u16> {
        let _start = self.brain_start.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancel.load(Ordering::SeqCst) {
            return Err(anyhow!("Cancelled"));
        }
        let cfg = self.config();
        if cfg.runtime.backend != RuntimeBackend::Freefall {
            return Err(anyhow!("the configured desktop runtime is command-based"));
        }
        let preset = find_model_preset(preset_id)
            .ok_or_else(|| anyhow!("unknown model preset `{preset_id}`"))?;
        let preset_id = preset.id;

        let bridge_info = if preset.provider.uses_bridge() {
            Some(self.ensure_bridge()?)
        } else {
            None
        };

        {
            let mut guard = self.brain.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(brain) = guard.as_mut() {
                let alive = brain.child.try_wait().ok().flatten().is_none();
                if alive
                    && brain.model_id == preset_id
                    && brain.drive == drive
                    && tcp_open(127, brain.port)
                {
                    return Ok(brain.port);
                }
                if let Some(mut old) = guard.take() {
                    if !alive {
                        self.log("freefall", "brain stopped unexpectedly; restarting");
                    }
                    old.stop();
                }
            }
        }

        cfg.ensure_data_dirs()?;
        let apprun = resolve_apprun(&cfg).ok_or_else(|| {
            anyhow!(
                "Freefall runtime entry point not found. Expected ~/.local/opt/freefall/squashfs-root/AppRun \
                 (set runtime.apprun, ANN_RUNTIME_APPRUN or legacy FREEFALL_UI_APPRUN)."
            )
        })?;
        if self.cancel.load(Ordering::SeqCst) {
            return Err(anyhow!("Cancelled"));
        }
        let port = choose_brain_port(cfg.brain_port)?;
        let socket_path = home_dir()
            .join(".freefall")
            .join(format!("control-{port}.sock"));
        let config_path = cfg.data_dir().join("runtime.toml");
        let toml = generated_runtime_toml(&cfg, preset, bridge_info.as_ref(), drive)?;
        std::fs::write(&config_path, toml)
            .with_context(|| format!("writing {}", config_path.display()))?;

        let log_path = cfg.logs_dir().join("brain.log");
        let log = crate::applog::open_helper_log(&log_path)
            .with_context(|| format!("opening {}", log_path.display()))?;
        let log_err = log.try_clone().ok();

        let mut cmd = Command::new(&apprun);
        cmd.args([
            "brain",
            "--config",
            &config_path.to_string_lossy(),
            "--port",
            &port.to_string(),
            "--only-named-hosted",
        ]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(log_err.map(Stdio::from).unwrap_or_else(Stdio::null));
        cmd.env_remove("FREEFALL_OWNER_TOKEN");
        cmd.env_remove("FREEFALL_OWNER_BRAIN");
        for (k, v) in &cfg.runtime.env {
            cmd.env(k, v);
        }
        if let Some(info) = &bridge_info {
            cmd.env("OPENAI_COMPATIBLE_API_KEY", &info.token);
        }
        crate::config::set_parent_death_signal(&mut cmd);
        let owner = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        cmd.env("FREEFALL_OWNER_TOKEN", &owner);
        let child = crate::config::spawn_long_lived(cmd)
            .with_context(|| format!("starting Freefall brain via {}", apprun.display()))?;
        let mut handle = BrainHandle {
            child,
            port,
            model_id: preset_id.to_string(),
            drive,
            socket_path,
            owner,
        };

        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                handle.stop();
                return Err(anyhow!("Cancelled"));
            }
            if tcp_open(127, port) {
                break;
            }
            if let Some(status) = handle.child.try_wait()? {
                let tail = tail_lines(&log_path, 12);
                return Err(anyhow!(
                    "Freefall brain exited before listening on port {port} ({status}): {}",
                    tail.replace('\n', " ")
                ));
            }
            if Instant::now() >= deadline {
                handle.stop();
                return Err(anyhow!(
                    "Freefall brain did not start listening on port {port}: {}",
                    tail_lines(&log_path, 8).replace('\n', " ")
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        *self.brain.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        self.log("freefall", &format!("brain ready on port {port}"));
        Ok(port)
    }

    pub fn brain_port(&self) -> Option<u16> {
        self.brain
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|b| b.port)
    }

    pub fn brain_log_path(&self) -> PathBuf {
        self.config().logs_dir().join("brain.log")
    }

    pub fn app_log_tail(&self, max_lines: usize) -> String {
        tail_lines(&self.config().logs_dir().join("app.log"), max_lines)
    }

    pub fn brain_log_tail(&self, max_lines: usize) -> String {
        tail_lines(&self.brain_log_path(), max_lines)
    }

    /// Run one request through the configured desktop runtime.
    pub fn run_task<F>(&self, opts: &TaskOptions, prompt: &str, mut on_event: F) -> TaskResult
    where
        F: FnMut(TaskEvent),
    {
        let started = Instant::now();
        self.cancel.store(false, Ordering::SeqCst);
        self.task_running.store(true, Ordering::SeqCst);
        let calls_before = self.model_calls();
        let mut result = self.run_task_inner(opts, prompt, &mut on_event);
        // A bridge that restarted during the run counts from zero.
        let calls = self.model_calls();
        let calls = calls.checked_sub(calls_before).unwrap_or(calls);
        if calls > 0 {
            on_event(TaskEvent::Stage(format!("Model requests used: {calls}")));
        }
        result.duration_ms = started.elapsed().as_millis() as u64;
        self.task_running.store(false, Ordering::SeqCst);
        let token = self.bridge_status().map(|b| b.token).unwrap_or_default();
        let (ran, refused) = action_counts(&result.lines);
        let outcome = match &result.error {
            Some(err) => format!(
                "ended: {}",
                crate::applog::redact(err, &[prompt.trim(), &token])
            ),
            None => "finished".into(),
        };
        self.log(
            "task",
            &format!(
                "{outcome}; mode {}{}, model {}, {:.1} s, exit {:?}, actions accepted {ran}, refused {refused}, model requests {calls}",
                opts.mode,
                if opts.fake { " (fake)" } else { "" },
                opts.model_id,
                result.duration_ms as f64 / 1000.0,
                result.exit_code
            ),
        );
        result
    }

    /// Refuse Drive early when the installed Freefall is too old for it, and
    /// give GNOME the app entry it needs to accept the stop shortcut.
    fn prepare_drive(&self, cfg: &Config) -> Result<()> {
        let apprun = resolve_apprun(cfg).ok_or_else(|| anyhow!("Freefall AppRun not found"))?;
        let help = Command::new(&apprun)
            .args(["client", "--help"])
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("starting {}", apprun.display()))?;
        let text = [help.stdout, help.stderr].concat();
        if !String::from_utf8_lossy(&text).contains("[--ask]") {
            return Err(anyhow!(
                "The installed Freefall is too old for Drive mode. Update it, then try again."
            ));
        }
        crate::install::ensure_freefall_entry()
    }

    /// Open a confirmed list of websites and apps. Nothing is sent to a model.
    pub fn run_launch(&self, plan: &crate::launcher::LaunchPlan) -> TaskResult {
        let started = Instant::now();
        let mut result = TaskResult::default();
        match crate::launcher::open(plan) {
            Ok(summary) => {
                result.success = true;
                result.summary = Some(summary);
            }
            Err(err) => result.error = Some(format!("{err:#}")),
        }
        result.lines = plan
            .targets
            .iter()
            .map(|t| format!("open {} · {}", t.label(), t.detail()))
            .collect();
        result.duration_ms = started.elapsed().as_millis() as u64;
        // Addresses and searches are private: only the count is logged.
        self.log(
            "open",
            &format!(
                "{} item(s) {}",
                plan.targets.len(),
                if result.success {
                    "opened"
                } else {
                    "not all opened"
                }
            ),
        );
        result
    }

    fn run_task_inner(
        &self,
        opts: &TaskOptions,
        prompt: &str,
        on_event: &mut dyn FnMut(TaskEvent),
    ) -> TaskResult {
        let prompt = prompt.trim();
        let mut result = TaskResult::default();
        if prompt.is_empty() {
            result.error = Some("Request is empty".into());
            return result;
        }
        let preset = match find_model_preset(&opts.model_id) {
            Some(p) => p,
            None => {
                result.error = Some(format!("Unknown model preset `{}`", opts.model_id));
                return result;
            }
        };
        let mode = opts.mode.trim();
        if !crate::config::is_mode(mode) {
            result.error = Some(format!("Unsupported mode `{mode}`"));
            return result;
        }
        let private_app = opts
            .private_app
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        if mode == "background" && private_app.is_none() {
            result.error = Some("Background mode needs a target app (--private APP)".into());
            return result;
        }
        let drive = mode == DRIVE_MODE;
        if drive && !opts.allow_control {
            result.error = Some("Nothing was done: you did not allow the desktop runtime to use your mouse and keyboard for this request.".into());
            return result;
        }
        // Drive works on the whole screen, not on one background app.
        let private_app = private_app.filter(|_| !drive);
        let cfg = self.config();
        if drive && cfg.runtime.backend == RuntimeBackend::Freefall {
            if let Err(err) = self.prepare_drive(&cfg) {
                result.error = Some(format!("{err:#}"));
                return result;
            }
        }
        if let Err(err) = cfg.ensure_data_dirs() {
            result.error = Some(format!("{err:#}"));
            return result;
        }
        // Real (non-demo) runs require the one-time provider notice consent.
        if !opts.fake && !cfg.has_provider_consent(&preset.provider) {
            result.error = Some(format!(
                "Provider consent required before sending your screen and requests to {} ({}); accept the privacy notice first",
                cfg.model_label(),
                cfg.provider_base_url()
            ));
            return result;
        }

        on_event(TaskEvent::Stage(format!(
            "Preparing {} · {mode}{}{}",
            cfg.model_label(),
            if opts.fake { " · fake demo" } else { "" },
            private_app
                .map(|a| format!(" · target {a}"))
                .unwrap_or_default()
        )));
        if cfg.runtime.backend == RuntimeBackend::Command {
            return self.run_command_task(&cfg, opts, prompt, preset, mode, private_app, on_event);
        }
        let port = match self.ensure_brain(preset.id, drive) {
            Ok(p) => p,
            Err(err) => {
                if self.cancel.load(Ordering::SeqCst) {
                    result.cancelled = true;
                    result.error = Some("Cancelled".into());
                } else {
                    result.error = Some(format!("{err:#}"));
                }
                return result;
            }
        };
        if self.cancel.load(Ordering::SeqCst) {
            result.cancelled = true;
            result.error = Some("Cancelled".into());
            return result;
        }
        on_event(TaskEvent::Stage(format!(
            "Desktop runtime ready on 127.0.0.1:{port} (model={})",
            cfg.model_label()
        )));

        let apprun = match resolve_apprun(&cfg) {
            Some(p) => p,
            None => {
                result.error = Some("Freefall AppRun not found".into());
                return result;
            }
        };
        let brain_url = format!("ws://127.0.0.1:{port}/v1/session");
        let timeout_secs = time_limit(&cfg, drive);
        let mut args: Vec<String> = vec![
            "client".into(),
            "--brain".into(),
            brain_url.clone(),
            "--text".into(),
            prompt.to_string(),
            "--mode".into(),
            mode.to_string(),
            "--yes".into(),
            "--seconds".into(),
            timeout_secs.to_string(),
            "--max-width".into(),
            cfg.runtime.max_width.clamp(320, 7680).to_string(),
        ];
        if let Some(app) = private_app {
            args.push("--private".into());
            args.push(app.to_string());
        }
        if opts.fake {
            args.push("--fake".into());
        }
        if drive {
            args.push("--allow-control".into());
            args.push("--allow-enter".into());
            args.push("--ask".into());
        }

        let mut cmd = Command::new(&apprun);
        cmd.args(&args);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd.env_remove("FREEFALL_OWNER_TOKEN");
        cmd.env_remove("FREEFALL_OWNER_BRAIN");
        for (k, v) in &cfg.runtime.env {
            cmd.env(k, v);
        }
        let owner = self
            .brain
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|b| b.port == port)
            .map(|b| b.owner.clone());
        let Some(owner) = owner else {
            result.error = Some("Brain changed during startup. Try the task again.".into());
            return result;
        };
        cmd.env("FREEFALL_OWNER_TOKEN", owner)
            .env("FREEFALL_OWNER_BRAIN", brain_url);
        if let Some(info) = self.bridge_status() {
            if preset.provider.uses_bridge() {
                cmd.env("OPENAI_COMPATIBLE_API_KEY", info.token);
            }
        }
        if self.cancel.load(Ordering::SeqCst) {
            result.cancelled = true;
            result.error = Some("Cancelled".into());
            return result;
        }
        crate::config::set_parent_death_signal(&mut cmd);
        let mut child = match crate::config::spawn_long_lived(cmd) {
            Ok(c) => c,
            Err(err) => {
                result.error = Some(format!("failed to start Freefall client: {err}"));
                return result;
            }
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (tx, rx) = mpsc::channel::<(bool, String)>();
        let stderr_lines = Arc::new(Mutex::new(Vec::<String>::new()));

        let mut readers = Vec::new();
        if let Some(out) = stdout {
            let tx = tx.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    match line {
                        Ok(line) => {
                            let _ = tx.send((false, line));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }
        if let Some(err) = stderr {
            let tx = tx.clone();
            let store = stderr_lines.clone();
            readers.push(std::thread::spawn(move || {
                for line in BufReader::new(err).lines() {
                    match line {
                        Ok(line) => {
                            store
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(line.clone());
                            let _ = tx.send((true, line));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }
        drop(tx);

        let deadline = Instant::now() + Duration::from_secs(timeout_secs + 15);
        let mut exit_status = None;
        let mut killed = false;
        let mut cancelled = false;
        let mut timed_out = false;
        let mut lines = Vec::<String>::new();

        loop {
            match rx.recv_timeout(Duration::from_millis(80)) {
                Ok((_is_err, line)) => {
                    lines.push(line.clone());
                    on_event(TaskEvent::Line(line));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
            if self.cancel.load(Ordering::SeqCst) {
                cancelled = true;
                killed = true;
                stop_client(&mut child, drive);
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(err) => {
                    result.error = Some(format!("waiting for Freefall client failed: {err}"));
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
            if Instant::now() >= deadline {
                timed_out = true;
                killed = true;
                stop_client(&mut child, drive);
                break;
            }
        }

        // Drain any lines already queued when the process exited.
        let drain_deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok((_is_err, line)) => {
                    lines.push(line.clone());
                    on_event(TaskEvent::Line(line));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= drain_deadline => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        for reader in readers {
            let _ = reader.join();
        }

        // The stop shortcut (or Esc twice) ends the client normally.
        let cancelled = cancelled || lines.iter().any(|l| l.starts_with("stopped: "));
        result.exit_code = exit_status.and_then(|s| s.code());
        result.cancelled = cancelled;
        result.timed_out = timed_out;
        result.success = !cancelled && !timed_out && !killed && result.exit_code == Some(0);
        result.lines = lines.clone();
        result.summary = extract_summary(&lines);
        if result.success {
            if let Some(why) = all_refused(&lines).filter(|_| mode == "background" || drive) {
                result.success = false;
                result.error = Some(why);
                return result;
            }
            result.summary.get_or_insert_with(|| NO_MESSAGE.into());
        }
        if cancelled {
            result.error = Some("Cancelled".into());
        } else if timed_out {
            result.error = Some(format!("Task timed out after {timeout_secs}s"));
        } else if lines.iter().any(|l| l.starts_with("error: needs_input:")) {
            result.success = false;
            result.error = Some(
                result
                    .summary
                    .clone()
                    .unwrap_or_else(|| "The task needs your input".into()),
            );
        } else if let Some(why) = why_stopped(&lines).filter(|_| !result.success) {
            result.error = Some(why);
        } else if !result.success {
            let stderr_tail = {
                let guard = stderr_lines.lock().unwrap_or_else(|e| e.into_inner());
                guard.iter().rev().find(|l| !l.trim().is_empty()).cloned()
            };
            let err_line = lines
                .iter()
                .rev()
                .find(|l| l.to_ascii_lowercase().contains("error"))
                .cloned();
            result.error =
                Some(stderr_tail.or(err_line).unwrap_or_else(|| {
                    format!("Freefall exited with code {:?}", result.exit_code)
                }));
        }
        result
    }

    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.stop_brain();
        self.stop_whisper();
        self.stop_bridge();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop_brain();
        self.stop_whisper();
        self.stop_bridge();
    }
}

/// End the Freefall client. In Drive mode it first gets two seconds to let go
/// of any key or mouse button it holds.
fn stop_client(child: &mut Child, drive: bool) {
    if drive {
        #[cfg(unix)]
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn resolve_apprun(cfg: &Config) -> Option<PathBuf> {
    if let Some(path) = &cfg.runtime.apprun {
        if path.is_file() {
            return Some(path.clone());
        }
    }
    let default = home_dir().join(".local/opt/freefall/squashfs-root/AppRun");
    default.is_file().then_some(default)
}

fn tcp_open(_host: u8, port: u16) -> bool {
    TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(200),
    )
    .is_ok()
}

fn choose_brain_port(start: u16) -> Result<u16> {
    let dir = home_dir().join(".freefall");
    for offset in 0..64u16 {
        let port = start.saturating_add(offset).max(1024);
        if port == 0 || port >= 65000 {
            break;
        }
        let sock = dir.join(format!("control-{port}.sock"));
        if sock.exists() {
            continue;
        }
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            drop(listener);
            return Ok(port);
        }
    }
    Err(anyhow!(
        "no free loopback port near {} for the Freefall brain",
        start
    ))
}

/// The most model requests one Drive run makes for its steps, so a task that
/// goes nowhere cannot run up a bill.
pub const DRIVE_MAX_STEPS: u32 = 30;
/// A model takes several seconds a step, so a real task needs minutes.
const DRIVE_MIN_SECS: u64 = 600;

fn time_limit(cfg: &Config, drive: bool) -> u64 {
    let secs = cfg.task_timeout_secs.max(10);
    if drive {
        secs.max(DRIVE_MIN_SECS)
    } else {
        secs
    }
}

fn generated_runtime_toml(
    cfg: &Config,
    preset: &crate::model_presets::ModelPreset,
    bridge: Option<&BridgeInfo>,
    drive: bool,
) -> Result<String> {
    let mut out = String::new();
    out.push_str(&format!("provider = \"{}\"\n", cfg.model_spec()));
    out.push_str("decider = \"local\"\n");
    out.push_str("stt = \"off\"\n");
    out.push_str(&format!("stt_language = \"{}\"\n", cfg.whisper.language));
    out.push_str("confirmations = true\n");
    // 0 is Freefall's own limit, which is too low for a real task.
    let turns = if drive { DRIVE_MAX_STEPS } else { 0 };
    out.push_str(&format!("max_turns = {turns}\n"));
    out.push_str(&format!("max_seconds = {}.0\n", time_limit(cfg, drive)));
    out.push_str("\n[base_urls]\n");
    match preset.provider {
        PresetProvider::Custom
        | PresetProvider::OpenCodeGo
        | PresetProvider::OpenCode
        | PresetProvider::Sarvam => {
            let info = bridge.ok_or_else(|| anyhow!("Model gateway is not running"))?;
            out.push_str(&format!("openai-compatible = \"{}\"\n", info.base_url));
        }
        PresetProvider::Ollama => {
            out.push_str(&format!(
                "ollama = \"{}\"\n",
                crate::model_presets::OLLAMA_BASE_URL
            ));
        }
    }
    Ok(out)
}

/// Freefall's own answer: its last "say:" line. Other lines are notices.
fn extract_summary(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .rev()
        .filter_map(|l| l.strip_prefix("say: "))
        .map(str::trim)
        .find(|text| !text.is_empty())
        .map(str::to_string)
}

pub fn read_tail(path: &Path, max_lines: usize) -> String {
    tail_lines(path, max_lines)
}

fn tail_lines(path: &Path, max_lines: usize) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = crate::applog::since_last_start(&text).lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_prefers_say_line() {
        let lines = vec![
            "session s_1 with freefall/0.2".to_string(),
            "c_0001 ok=true".to_string(),
            "say: Hello there".to_string(),
        ];
        assert_eq!(extract_summary(&lines).as_deref(), Some("Hello there"));
    }

    #[test]
    fn notices_are_never_the_answer() {
        // The lines of a real run that ended without a "say:" line.
        let lines: Vec<String> = [
            "session s_1 with freefall/0.2",
            "consent: accepted on an earlier run for these recipients",
            "Freefall is sharing your full screen (display 1) with the brain",
            "c_000000000002 ok=true ",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(extract_summary(&lines), None);
        assert_eq!(action_counts(&lines), (1, 0));
    }

    #[test]
    fn a_stopped_task_says_why() {
        let lines = |all: &[&str]| all.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        // The lines of a real failed run.
        let why = why_stopped(&lines(&[
            "c_000000000007 ok=true ",
            "c_000000000008 ok=false no_frame_mapping",
            "log: brain error stopped: Task stopped: command failed or denied",
            "error: task stopped",
        ]));
        assert!(why.unwrap().contains("answered too late"));
        let why = why_stopped(&lines(&[
            "c_1 ok=true ",
            "log: brain error stopped: Task stopped: command failed or denied",
        ]));
        assert!(why.unwrap().contains("do that step yourself"));
        let why = why_stopped(&lines(&[
            "log: confirm false: press return (button \"Send\")",
            "log: brain error stopped: Task stopped: command failed or denied",
        ]));
        assert!(why.unwrap().contains("press return (button \"Send\")"));
        let why = why_stopped(&lines(&["log: x: Task stopped: no fresh frame"]));
        assert_eq!(why.unwrap(), "Desktop runtime stopped: no fresh frame.");
        assert_eq!(why_stopped(&lines(&["say: hello"])), None);
    }

    #[test]
    fn real_tasks_are_told_from_questions() {
        for task in [
            "Hey man, what's up?\n Maybe just do one thing, open LinkedIn in a new tab\n and search for canonical jobs\n and see if there is any job available for my role?",
            "search for canonical jobs on linkedin",
            "can you open the calculator?",
            "What a day. Close all my tabs",
        ] {
            assert!(wants_action(task), "{task}");
        }
        for question in [
            "what you can do for me",
            "what is on my screen?",
            "how do I open a file in vim?",
            "summarise this page",
        ] {
            assert!(!wants_action(question), "{question}");
        }
    }

    #[test]
    fn drive_runs_get_more_steps_and_time() {
        let cfg = Config::default();
        let qwen = find_model_preset("qwen").unwrap();
        let limits = |drive| {
            let toml = generated_runtime_toml(&cfg, qwen, None, drive).unwrap();
            toml.lines()
                .filter(|l| l.starts_with("max_"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        assert_eq!(limits(false), "max_turns = 0, max_seconds = 240.0");
        assert_eq!(limits(true), "max_turns = 30, max_seconds = 600.0");
    }

    #[test]
    fn drive_needs_a_yes_for_the_request() {
        let mut cfg = Config::default();
        let preset = find_model_preset("deepseek-flash").unwrap();
        cfg.grant_provider_consent(&preset.provider);
        let engine = Engine::new(cfg.clone());
        let opts = TaskOptions {
            mode: DRIVE_MODE.into(),
            ..TaskOptions::from_config(&cfg)
        };
        assert!(!opts.allow_control);
        let result = engine.run_task(&opts, "click", |_| panic!("started"));
        assert!(result.error.unwrap().contains("did not allow"));
        assert!(engine.brain_port().is_none());
    }

    #[test]
    fn a_run_with_only_refusals_is_explained() {
        let line = |s: &str| vec![format!("c_0001 ok=false {s}")];
        let why = |s: &str| all_refused(&line(s)).unwrap();
        assert!(
            why("bad_command: this client cannot open apps or folders yet").contains("open gmail")
        );
        assert!(why("background_unsupported: x").contains("labelled controls"));
        assert!(why("stale_target").ends_with("stale_target"));
        let mut mixed = line("stale_target");
        mixed.push("c_0002 ok=true".into());
        assert_eq!(all_refused(&mixed), None);
        assert_eq!(all_refused(&[]), None);
    }

    #[test]
    fn consent_is_required_for_real_runs_and_remembered_per_provider() {
        let mut cfg = Config::default();
        cfg.fake = false;
        let engine = Engine::new(cfg.clone());
        let real = TaskOptions {
            model_id: "deepseek-flash-fast".into(),
            mode: "dry-run".into(),
            private_app: None,
            fake: false,
            allow_control: false,
        };
        let demo = TaskOptions {
            fake: true,
            ..real.clone()
        };
        assert!(engine.consent_required(&real).is_some());
        assert!(engine.consent_required(&demo).is_none());
        let preset = find_model_preset("deepseek-flash-fast").unwrap();
        cfg.grant_provider_consent(&preset.provider);
        assert!(cfg.has_provider_consent(&preset.provider));
        engine.update_config(cfg);
        assert!(engine.consent_required(&real).is_none());
        // A different provider asks again.
        let other = TaskOptions {
            model_id: "sarvam-gemma4".into(),
            ..real.clone()
        };
        assert!(engine.consent_required(&other).is_some());
    }

    #[test]
    fn cancel_during_brain_startup_returns_promptly() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("slow-apprun");
        std::fs::write(&script, "#!/bin/sh\nsleep 12\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut cfg = Config::default();
        cfg.fake = true;
        cfg.data_dir = Some(dir.path().join("data"));
        cfg.runtime.apprun = Some(script);
        cfg.brain_port = port;
        let engine = Arc::new(Engine::new(cfg));
        let opts = TaskOptions {
            model_id: "qwen".into(),
            mode: "dry-run".into(),
            private_app: None,
            fake: true,
            allow_control: false,
        };
        let engine_bg = engine.clone();
        let handle = std::thread::spawn(move || engine_bg.run_task(&opts, "hello", |_| {}));
        let start = Instant::now();
        while !engine.is_task_running() && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(300));
        let stop_at = Instant::now();
        engine.stop_task();
        let result = handle.join().unwrap();
        assert!(result.cancelled, "result should be cancelled: {result:?}");
        assert!(
            stop_at.elapsed() < Duration::from_millis(500),
            "cancel took {:?}",
            stop_at.elapsed()
        );
    }

    #[test]
    fn generated_toml_points_at_bridge_or_ollama() {
        let mut cfg = Config::default();
        cfg.whisper.language = "en".into();
        let fast = find_model_preset("deepseek-flash-fast").unwrap();
        cfg.model = fast.id.into();
        let bridge = BridgeInfo {
            port: 18770,
            token: "t".into(),
            base_url: "http://127.0.0.1:18770/v1".into(),
        };
        let toml = generated_runtime_toml(&cfg, fast, Some(&bridge), false).unwrap();
        assert!(
            toml.contains("provider = \"openai-compatible:opencode-go/deepseek-v4.1-flash-fast\"")
        );
        assert!(toml.contains("openai-compatible = \"http://127.0.0.1:18770/v1\""));
        let qwen = find_model_preset("qwen").unwrap();
        cfg.model = qwen.id.into();
        let toml = generated_runtime_toml(&cfg, qwen, None, true).unwrap();
        assert!(toml.contains("provider = \"ollama:qwen3.5:4b\""));

        // Custom provider: arbitrary OpenAI-compatible model through the local gateway.
        cfg.model = "custom".into();
        cfg.provider.base_url = "https://provider.example/v1".into();
        cfg.provider.model = "vendor/model-x".into();
        let custom = find_model_preset("custom").unwrap();
        let toml = generated_runtime_toml(&cfg, custom, Some(&bridge), false).unwrap();
        assert!(toml.contains("provider = \"openai-compatible:custom/vendor/model-x\""));
        assert!(toml.contains("openai-compatible = \"http://127.0.0.1:18770/v1\""));
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(path: &Path, body: &str) {
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[test]
    fn warmup_survives_and_recovers_after_process_exit_and_missing_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            data_dir: Some(tmp.path().join("data")),
            ..Config::default()
        };
        let exe = tmp.path().join("speech");
        cfg.whisper.binary = exe.clone();
        cfg.whisper.model = tmp.path().join("model");
        std::fs::write(&cfg.whisper.model, "dummy").unwrap();
        let engine = Arc::new(Engine::new(cfg));
        assert!(engine.ensure_whisper().is_err());
        script(
            &exe,
            r#"#!/usr/bin/python3
from http.server import HTTPServer,BaseHTTPRequestHandler
import sys
class H(BaseHTTPRequestHandler):
 def do_GET(self):
  self.send_response(200 if self.path=='/health' else 404)
  self.end_headers()
 def do_POST(self):
  self.rfile.read(int(self.headers['Content-Length']))
  self.send_response(200)
  self.end_headers()
  self.wfile.write(b'{"text":"recovered"}')
HTTPServer(('127.0.0.1',int(sys.argv[sys.argv.index('--port')+1])),H).serve_forever()
"#,
        );
        let worker = engine.clone();
        std::thread::spawn(move || worker.ensure_whisper())
            .join()
            .unwrap()
            .unwrap();
        std::thread::sleep(Duration::from_secs(2));
        assert!(engine.whisper_live_ready());
        assert!(engine.whisper_error().is_none());
        engine.stop_whisper();
        assert!(!engine.whisper_live_ready());
        engine.ensure_whisper().unwrap();
        assert!(engine.whisper_live_ready());
    }
    #[test]
    fn repeated_requests_share_brain_and_verify_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("runtime");
        script(
            &exe,
            r#"#!/usr/bin/python3
import sys,socket,os,pathlib
p=pathlib.Path(__file__).with_name("starts")
if sys.argv[1]=="brain":
 s=socket.socket(); s.bind(("127.0.0.1",int(sys.argv[sys.argv.index("--port")+1]))); s.listen()
 with p.open("a") as f:f.write(os.environ["FREEFALL_OWNER_TOKEN"]+"\n")
 while True:s.accept()[0].close()
else:
 assert os.environ["FREEFALL_OWNER_TOKEN"]==p.read_text().strip()
 print("say: ok")
"#,
        );
        let mut cfg = Config::default();
        cfg.runtime.apprun = Some(exe);
        cfg.data_dir = Some(tmp.path().join("data"));
        cfg.brain_port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let engine = Arc::new(Engine::new(cfg));
        for _ in 0..3 {
            let worker = engine.clone();
            let result = std::thread::spawn(move || {
                worker.run_task(
                    &TaskOptions {
                        model_id: "qwen".into(),
                        mode: "dry-run".into(),
                        private_app: None,
                        fake: true,
                        allow_control: false,
                    },
                    "test",
                    |_| {},
                )
            })
            .join()
            .unwrap();
            assert!(result.success, "{result:?}");
        }
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("starts"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    #[test]
    fn command_backend_runs_configured_executable_with_runtime_contract() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("runtime");
        script(
            &exe,
            r#"#!/bin/sh
set -eu
[ "$1" = "first" ]
[ "$2" = "hello command runtime" ]
[ "$ANN_RUNTIME_TASK" = "hello command runtime" ]
[ "$ANN_RUNTIME_MODE" = "dry-run" ]
[ "$ANN_RUNTIME_PROVIDER_MODEL" = "qwen3.5:4b" ]
[ "$ANN_RUNTIME_PROVIDER_SPEC" = "ollama:qwen3.5:4b" ]
[ "$ANN_RUNTIME_FAKE" = "1" ]
echo "runtime-arg:$1"
echo "say: runtime ok"
"#,
        );
        let mut cfg = Config::default();
        cfg.data_dir = Some(tmp.path().join("data"));
        cfg.runtime.backend = crate::config::RuntimeBackend::Command;
        cfg.runtime.command = Some(exe);
        cfg.runtime.args = vec!["first".into()];
        let engine = Engine::new(cfg.clone());
        let opts = TaskOptions::from_config(&cfg);
        let opts = TaskOptions {
            model_id: "qwen".into(),
            fake: true,
            ..opts
        };
        let result = engine.run_task(&opts, "hello command runtime", |_| {});
        assert!(result.success, "{result:?}");
        assert_eq!(result.summary.as_deref(), Some("runtime ok"));
        assert!(result.lines.iter().any(|l| l.contains("runtime-arg:first")));
        assert!(engine.brain_port().is_none());
    }

    #[test]
    fn command_backend_receives_loopback_gateway_contract_for_hosted_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("runtime");
        script(
            &exe,
            r#"#!/bin/sh
set -eu
[ -n "$ANN_RUNTIME_GATEWAY_URL" ]
[ -n "$ANN_RUNTIME_GATEWAY_TOKEN" ]
[ "$ANN_RUNTIME_PROVIDER_MODEL" = "vendor/model-x" ]
[ "$ANN_RUNTIME_PROVIDER_SPEC" = "openai-compatible:custom/vendor/model-x" ]
echo "say: bridge contract ok"
"#,
        );
        let mut cfg = Config::default();
        cfg.data_dir = Some(tmp.path().join("data"));
        cfg.model = "custom".into();
        cfg.provider.base_url = "https://provider.example/v1".into();
        cfg.provider.model = "vendor/model-x".into();
        cfg.bridge_port = 0;
        cfg.runtime.backend = crate::config::RuntimeBackend::Command;
        cfg.runtime.command = Some(exe);
        let engine = Engine::new(cfg.clone());
        let opts = TaskOptions {
            fake: true,
            ..TaskOptions::from_config(&cfg)
        };
        let result = engine.run_task(&opts, "hello hosted", |_| {});
        assert!(result.success, "{result:?}");
        assert_eq!(result.summary.as_deref(), Some("bridge contract ok"));
        assert!(engine.bridge_status().is_some());
    }

    #[test]
    fn denied_task_never_starts_brain() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: Some(tmp.path().join("data")),
            ..Config::default()
        };
        let opts = TaskOptions::from_config(&cfg);
        let e = Engine::new(cfg);
        let result = e.run_task(&opts, "test", |_| panic!("unexpected launch"));
        assert!(result.error.unwrap().contains("consent"));
        assert!(e.brain_port().is_none());
    }
}

#[cfg(all(test, feature = "ui"))]
impl Engine {
    pub(crate) fn end_test_whisper(&self) {
        self.whisper
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .end_test_child();
    }
}
