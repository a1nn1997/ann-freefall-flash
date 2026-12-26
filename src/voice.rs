//! Local voice pipeline: microphone recording with PipeWire's `pw-record`,
//! WAV validation, and on-device transcription through the same local
//! Whisper server used by Freefall Voice.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::multipart::{Form, Part};
use reqwest::blocking::Client;
use serde_json::Value;

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct WavInfo {
    pub duration_s: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub rms: f64,
}

/// Parse and validate an uncompressed 16-bit PCM WAV file.
pub fn parse_wav_info(path: &Path) -> Result<WavInfo> {
    let bytes = std::fs::read(path).with_context(|| format!("reading WAV {}", path.display()))?;
    parse_wav_bytes(&bytes)
}

pub fn parse_wav_bytes(bytes: &[u8]) -> Result<WavInfo> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        bail!("Expected an uncompressed 16-bit PCM WAV");
    }
    let mut pos = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = start.saturating_add(size);
        if end > bytes.len() {
            bail!("Truncated WAV chunk");
        }
        if id == b"fmt " && end - start >= 16 {
            let f = &bytes[start..end];
            let audio_format = u16::from_le_bytes(f[0..2].try_into().unwrap());
            let channels = u16::from_le_bytes(f[2..4].try_into().unwrap());
            let sample_rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
            let bits = u16::from_le_bytes(f[14..16].try_into().unwrap());
            format = Some((audio_format, channels, sample_rate, bits));
        } else if id == b"data" {
            data = Some(&bytes[start..end]);
        }
        pos = start.saturating_add(size).saturating_add(size & 1);
        if pos > bytes.len() {
            break;
        }
    }
    let (audio_format, channels, sample_rate, bits) =
        format.ok_or_else(|| anyhow!("WAV has no fmt chunk"))?;
    if audio_format != 1 || bits != 16 {
        bail!("Expected uncompressed 16-bit PCM WAV");
    }
    if channels == 0 || channels > 2 || sample_rate == 0 {
        bail!("Empty or unsupported WAV");
    }
    let data = data.ok_or_else(|| anyhow!("WAV has no data chunk"))?;
    let sample_count = data.len() / 2;
    if sample_count == 0 || data.len() % (channels as usize * 2) != 0 {
        bail!("Truncated WAV");
    }
    let mut sum_sq = 0f64;
    for chunk in data[..sample_count * 2].chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as f64;
        sum_sq += sample * sample;
    }
    let rms = (sum_sq / sample_count as f64).sqrt();
    let frames = sample_count / channels as usize;
    Ok(WavInfo {
        duration_s: frames as f64 / sample_rate as f64,
        sample_rate,
        channels,
        rms,
    })
}

pub fn is_silence(info: &WavInfo) -> bool {
    info.duration_s < 0.2 || info.rms < 90.0
}

pub struct WhisperServer {
    base_url: String,
    port: u16,
    child: Option<Child>,
    log_path: PathBuf,
    external: bool,
}

impl WhisperServer {
    pub fn start(config: &Config) -> Result<Self> {
        let logs = config.logs_dir();
        std::fs::create_dir_all(&logs).ok();
        let log_path = logs.join("whisper.log");

        if let Some(url) = config
            .whisper
            .url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let base = url.trim_end_matches('/').to_string();
            if http_ok(
                &format!("{}/health", base.trim_end_matches("/v1")),
                Duration::from_millis(900),
            ) {
                let port = port_of(&base).unwrap_or(0);
                return Ok(Self {
                    base_url: base,
                    port,
                    child: None,
                    log_path,
                    external: true,
                });
            }
        }
        if !config.whisper.auto_start {
            bail!("Whisper server is not reachable and auto_start is disabled");
        }
        let binary = &config.whisper.binary;
        let model = &config.whisper.model;
        if !binary.is_file() {
            bail!(
                "Whisper server binary not found at {} (set whisper.binary or ANN_WHISPER_BIN)",
                binary.display()
            );
        }
        if !model.is_file() {
            bail!(
                "Whisper model not found at {} (set whisper.model or ANN_WHISPER_MODEL)",
                model.display()
            );
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).context("picking Whisper port")?;
        let port = listener.local_addr()?.port();
        drop(listener);

        let log = crate::applog::open_helper_log(&log_path)
            .with_context(|| format!("opening {}", log_path.display()))?;
        let log_err = log.try_clone().ok();
        let mut cmd = Command::new(binary);
        cmd.args([
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--threads",
            &config.whisper.threads.max(1).to_string(),
            "--language",
            "auto",
            "--inference-path",
            "/v1/audio/transcriptions",
            "--model",
            &model.to_string_lossy(),
        ]);
        if config.whisper.vad_model.is_file() {
            cmd.args([
                "--vad",
                "--vad-model",
                &config.whisper.vad_model.to_string_lossy(),
            ]);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(log_err.map(Stdio::from).unwrap_or_else(Stdio::null));
        crate::config::set_parent_death_signal(&mut cmd);
        let mut child = crate::config::spawn_long_lived(cmd)
            .with_context(|| format!("starting Whisper at {}", binary.display()))?;

        let base_url = format!("http://127.0.0.1:{port}/v1");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait()? {
                let tail = tail_file(&log_path, 600);
                bail!(
                    "Whisper failed to start ({status}): {}",
                    tail.replace('\n', " ")
                );
            }
            if http_ok(
                &format!("http://127.0.0.1:{port}/health"),
                Duration::from_millis(500),
            ) {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Whisper startup timed out");
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(Self {
            base_url,
            port,
            child: Some(child),
            log_path,
            external: false,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn is_external(&self) -> bool {
        self.external
    }

    pub fn log_path(&self) -> &Path {
        &self.log_path
    }

    /// Whether this server can still serve requests. Managed processes are
    /// checked with try_wait(); external URLs are probed via their health path.
    pub fn is_alive(&mut self) -> bool {
        if let Some(child) = self.child.as_mut() {
            return matches!(child.try_wait(), Ok(None));
        }
        if self.external {
            return http_ok(
                &format!("{}/health", self.base_url.trim_end_matches("/v1")),
                Duration::from_millis(350),
            );
        }
        false
    }

    /// How a server started by this app ended, if it did. Never blocks, so the
    /// window can ask on every frame; external servers are checked on use.
    pub fn exited(&mut self) -> Option<String> {
        match self.child.as_mut()?.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }

    fn transcribe(&self, wav: &[u8], language: &str, duration: f64) -> Result<String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(180))
            .no_proxy()
            .build()
            .context("building HTTP client")?;
        let mut form = Form::new();
        let lang = language.trim();
        if !lang.is_empty() && !lang.eq_ignore_ascii_case("auto") {
            form = form.text("language", lang.to_string());
        }
        // Keep the full context for long recordings and external providers.
        if !self.external {
            form = form.text("audio_ctx", if duration <= 7.0 { "512" } else { "0" });
        }
        let part = Part::bytes(wav.to_vec())
            .file_name("speech.wav")
            .mime_str("audio/wav")
            .context("building audio upload")?;
        form = form.part("file", part);
        let url = format!("{}/audio/transcriptions", self.base_url);
        let resp = client
            .post(&url)
            .multipart(form)
            .send()
            .with_context(|| format!("posting audio to local Whisper at {url}"))?;
        let status = resp.status();
        if !status.is_success() {
            bail!("Whisper HTTP {}", status.as_u16());
        }
        let value: Value = resp.json().context("parsing Whisper response")?;
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Invalid transcription response"))?;
        Ok(text.trim().to_string())
    }
}

impl Drop for WhisperServer {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn http_ok(url: &str, timeout: Duration) -> bool {
    Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .ok()
        .and_then(|c| c.get(url).send().ok())
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

fn port_of(url: &str) -> Option<u16> {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let host = rest.split('/').next().unwrap_or(rest);
    host.rsplit_once(':')?.1.parse().ok()
}

fn tail_file(path: &Path, max_chars: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let text = crate::applog::since_last_start(&text).to_string();
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

/// Removes a temporary recording file when dropped, on success or failure.
pub struct FileRemovalGuard {
    path: PathBuf,
}

impl FileRemovalGuard {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl Drop for FileRemovalGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub struct Recording {
    child: Child,
    path: PathBuf,
    log_path: PathBuf,
    stopped: bool,
}

impl Recording {
    pub fn start(config: &Config, path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        config.ensure_data_dirs()?;
        let log_path = config.logs_dir().join("recorder.log");
        let log = crate::applog::open_helper_log(&log_path).context("opening recorder log")?;
        let log_err = log.try_clone().ok();
        let mut cmd = Command::new(&config.recorder);
        cmd.args([
            "--rate",
            "16000",
            "--channels",
            "1",
            "--format",
            "s16",
            &path.to_string_lossy(),
        ]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log_err.map(Stdio::from).unwrap_or_else(Stdio::null));
        crate::config::set_parent_death_signal(&mut cmd);
        let child = crate::config::spawn_long_lived(cmd)
            .with_context(|| format!("starting recorder {}", config.recorder.display()))?;
        Ok(Self {
            child,
            path: path.to_path_buf(),
            log_path,
            stopped: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Stop recording (SIGINT, like Ctrl+C in the terminal workflow), wait for
    /// the WAV to finalize and validate it.
    pub fn stop(&mut self) -> Result<PathBuf> {
        if self.stopped {
            return Ok(self.path.clone());
        }
        if let Some(status) = self.child.try_wait()? {
            self.stopped = true;
            let tail = tail_file(&self.log_path, 400);
            bail!(
                "Recorder exited early ({}): {}",
                status,
                tail.replace('\n', " ")
            );
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGINT);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.child.try_wait()?.is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        self.stopped = true;
        // pw-record may return 1 after SIGINT even for a valid WAV, so validate
        // the file instead of trusting the exit code.
        let info = parse_wav_info(&self.path)?;
        if info.duration_s <= 0.0 {
            bail!("Recorder produced an empty WAV");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(self.path.clone())
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if !self.stopped {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.stopped = true;
        }
        // Includes closing the UI mid-recording and early recorder failure.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// High-level transcription used by the CLI and UI after a WAV is recorded or
/// passed with `--check-audio`.
pub fn transcribe_wav_file(server: &WhisperServer, path: &Path, language: &str) -> Result<String> {
    let info = parse_wav_info(path)?;
    if is_silence(&info) {
        bail!("No clear speech detected");
    }
    let bytes = std::fs::read(path)?;
    let text = server.transcribe(&bytes, language, info.duration_s)?;
    if text.trim().is_empty() {
        bail!("No speech detected");
    }
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_bytes(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data_len = samples.len() * 2;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn parses_pcm_and_detects_silence() {
        let loud = wav_bytes(16000, 1, &[1000; 16000]);
        let info = parse_wav_bytes(&loud).unwrap();
        assert!((info.duration_s - 1.0).abs() < 0.001);
        assert_eq!(info.sample_rate, 16000);
        assert!(!is_silence(&info));
        let quiet = wav_bytes(16000, 1, &[10; 16000]);
        assert!(is_silence(&parse_wav_bytes(&quiet).unwrap()));
        let short = wav_bytes(16000, 1, &[1000; 100]);
        assert!(is_silence(&parse_wav_bytes(&short).unwrap()));
        assert!(parse_wav_bytes(b"not a wav").is_err());
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    #[test]
    fn error_and_early_drop_remove_private_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("voice.wav");
        let mut cfg = Config {
            data_dir: Some(dir.path().join("data")),
            ..Config::default()
        };
        cfg.recorder = PathBuf::from("/bin/false");
        {
            let mut recording = Recording::start(&cfg, &path).unwrap();
            std::fs::write(&path, b"invalid").unwrap();
            assert!(recording.stop().is_err());
        }
        assert!(!path.exists());
        {
            let _guard = FileRemovalGuard::new(&path);
            std::fs::write(&path, b"invalid").unwrap();
            assert!(parse_wav_info(&path).is_err());
        }
        assert!(!path.exists());
    }
}

#[cfg(all(test, feature = "ui"))]
impl WhisperServer {
    pub(crate) fn end_test_child(&mut self) {
        let own = self.child.as_mut().expect("a managed test child");
        own.kill().unwrap();
        own.wait().unwrap();
    }
}
