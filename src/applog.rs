//! Small on-disk logs: `logs/app.log` for the app's own events, and append-only
//! logs for the helper programs. Requests, transcripts and keys are never
//! written here; callers pass them to [`redact`] first.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Logs are rotated to `<name>.1` once they grow past this size.
const MAX_LOG_BYTES: u64 = 1_000_000;
const MAX_MESSAGE_CHARS: usize = 600;
const START_MARK: &str = "--- started ";

fn rotate(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let mut old = path.as_os_str().to_owned();
        old.push(".1");
        let _ = std::fs::rename(path, old);
    }
}

fn open_append(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rotate(path);
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    Ok(file)
}

fn now() -> String {
    chrono::Local::now()
        .format("%Y-%m-%d %H:%M:%S%.3f %z")
        .to_string()
}

/// Open a helper's log for appending and mark where this start begins.
pub fn open_helper_log(path: &Path) -> std::io::Result<File> {
    let mut file = open_append(path)?;
    writeln!(file, "{START_MARK}{} ---", now())?;
    Ok(file)
}

/// The part of a helper log written since its last start.
pub fn since_last_start(text: &str) -> &str {
    match text.rfind(START_MARK) {
        Some(at) => text[at..].split_once('\n').map_or("", |(_, rest)| rest),
        None => text,
    }
}

/// Append one timed line to `<logs>/app.log`. Logging never fails a request.
pub fn log(logs_dir: &Path, area: &str, message: &str) {
    let mut text: String = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX_MESSAGE_CHARS {
        text = text.chars().take(MAX_MESSAGE_CHARS).collect();
        text.push('…');
    }
    if let Ok(mut file) = open_append(&logs_dir.join("app.log")) {
        let _ = file.write_all(format!("{} [{area}] {text}\n", now()).as_bytes());
    }
}

/// Replace private text (a request, a transcript, a token) in a log message.
pub fn redact(message: &str, secrets: &[&str]) -> String {
    let mut out = message.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if !secret.is_empty() {
            out = out.replace(secret, "[hidden]");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_log_appends_and_helper_logs_keep_earlier_starts() {
        let dir = tempfile::tempdir().unwrap();
        log(dir.path(), "voice", "first\nproblem");
        log(dir.path(), "task", "second");
        let text = std::fs::read_to_string(dir.path().join("app.log")).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("[voice] first problem"));

        let path = dir.path().join("helper.log");
        writeln!(open_helper_log(&path).unwrap(), "old").unwrap();
        writeln!(open_helper_log(&path).unwrap(), "new").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("old") && text.contains("new"));
        assert_eq!(since_last_start(&text), "new\n");
        assert_eq!(since_last_start("no marker"), "no marker");
    }

    #[test]
    fn large_logs_rotate_and_private_text_is_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        std::fs::write(&path, vec![b'x'; MAX_LOG_BYTES as usize + 1]).unwrap();
        log(dir.path(), "task", "after rotation");
        assert!(std::fs::metadata(&path).unwrap().len() < 200);
        assert!(dir.path().join("app.log.1").is_file());
        assert_eq!(
            redact(
                "bad request: call Ana (tok123)",
                &["call Ana", "tok123", ""]
            ),
            "bad request: [hidden] ([hidden])"
        );
    }
}
