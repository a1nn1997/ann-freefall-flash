//! Persistent task/session history under `<data_dir>/sessions.json`.
//!
//! One session is a conversation of turns; each voice or typed request appends
//! a turn with its selected model, mode, live log lines, outcome and summary.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::{atomic_write, Config};

const MAX_LINES_PER_TURN: usize = 500;
const MAX_CHARS_PER_LINE: usize = 600;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Turn {
    pub id: String,
    pub prompt: String,
    /// `voice` or `text`
    pub source: String,
    pub model_id: String,
    pub model_label: String,
    pub mode: String,
    pub private_app: Option<String>,
    pub fake: bool,
    pub owner_pid: Option<u32>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    /// running, completed, failed, cancelled, interrupted
    pub status: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub lines: Vec<String>,
}

impl Turn {
    pub fn new(
        prompt: &str,
        source: &str,
        model_id: &str,
        model_label: &str,
        mode: &str,
        private_app: Option<&str>,
        fake: bool,
    ) -> Self {
        Self {
            id: format!("t_{}", uuid::Uuid::new_v4().simple()),
            prompt: prompt.trim().to_string(),
            source: source.into(),
            model_id: model_id.into(),
            model_label: model_label.into(),
            mode: mode.into(),
            private_app: private_app.map(str::to_string),
            fake,
            owner_pid: Some(std::process::id()),
            started_at: Utc::now(),
            ended_at: None,
            duration_ms: 0,
            status: "running".into(),
            summary: None,
            error: None,
            lines: Vec::new(),
        }
    }

    pub fn push_line(&mut self, line: &str) {
        let clean = strip_ansi(line);
        let clean = if clean.chars().count() > MAX_CHARS_PER_LINE {
            let mut out: String = clean.chars().take(MAX_CHARS_PER_LINE).collect();
            out.push('…');
            out
        } else {
            clean
        };
        self.lines.push(clean);
        if self.lines.len() > MAX_LINES_PER_TURN {
            let drain = self.lines.len() - MAX_LINES_PER_TURN;
            self.lines.drain(0..drain);
        }
    }

    /// How many computer actions Freefall reported as accepted and refused.
    fn action_counts(&self) -> (usize, usize) {
        crate::engine::action_counts(&self.lines)
    }

    /// True when the run only planned or explained: nothing really happened.
    pub fn is_simulated(&self) -> bool {
        self.status == "completed"
            && self.mode != crate::engine::DIRECT_MODE
            && (self.fake || matches!(self.mode.as_str(), "dry-run" | "guide"))
            && self.action_counts() != (0, 0)
    }

    /// The outcome in plain words. Simulated runs are never called "Done".
    pub fn outcome_label(&self) -> &str {
        match self.status.as_str() {
            "completed" if self.is_simulated() => crate::engine::SIMULATED_LABEL,
            "completed" => "Done",
            "failed" => "Failed",
            "running" => "Working",
            "cancelled" => "Cancelled",
            "interrupted" => "Interrupted",
            other => other,
        }
    }

    pub fn is_running(&self) -> bool {
        self.status == "running"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRecord {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub turns: Vec<Turn>,
}

impl Default for SessionRecord {
    fn default() -> Self {
        let now = Utc::now();
        Self {
            id: new_session_id(),
            title: "New session".into(),
            created_at: now,
            updated_at: now,
            turns: Vec::new(),
        }
    }
}

impl SessionRecord {
    pub fn new(title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: new_session_id(),
            title: title.into(),
            created_at: now,
            updated_at: now,
            turns: Vec::new(),
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }

    pub fn derive_title(&mut self, prompt: &str) {
        if self.title.trim().is_empty() || self.title == "New session" {
            let text = prompt.trim().replace('\n', " ");
            let mut title: String = text.chars().take(52).collect();
            if text.chars().count() > 52 {
                title.push('…');
            }
            if !title.is_empty() {
                self.title = title;
            }
        }
    }

    pub fn active_turn(&self) -> Option<&Turn> {
        self.turns.iter().rev().find(|t| t.is_running())
    }
}

fn new_session_id() -> String {
    format!(
        "s_{}_{}",
        Utc::now().format("%Y%m%d-%H%M%S"),
        &uuid::Uuid::new_v4().simple().to_string()[..6]
    )
}

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if matches!(chars.peek(), Some('[')) {
                chars.next();
                while let Some(next) = chars.next() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
                continue;
            }
            continue;
        }
        if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

struct HistoryLock {
    file: std::fs::File,
}

impl Drop for HistoryLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe {
                libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }
}

fn lock_history(path: &Path) -> Result<HistoryLock> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("path has no parent: {}", path.display()))?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sessions");
    let lock_path = parent.join(format!(".{name}.lock"));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("opening lock file {}", lock_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
            if rc == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(anyhow::anyhow!("locking {}: {err}", lock_path.display()));
            }
        }
    }
    Ok(HistoryLock { file })
}

fn read_sessions_file(path: &Path) -> Result<Vec<SessionRecord>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&data).with_context(|| format!("parsing {}", path.display()))
}

fn turn_rank(turn: &Turn) -> (u8, i64, i64) {
    let terminal = u8::from(matches!(
        turn.status.as_str(),
        "completed" | "failed" | "cancelled" | "interrupted"
    ));
    let ended = turn
        .ended_at
        .map(|t| t.timestamp_millis())
        .unwrap_or(i64::MIN);
    (terminal, ended, turn.started_at.timestamp_millis())
}

fn merge_sessions(disk: Vec<SessionRecord>, local: Vec<SessionRecord>) -> Vec<SessionRecord> {
    let mut map: BTreeMap<String, SessionRecord> =
        disk.into_iter().map(|s| (s.id.clone(), s)).collect();
    for session in local {
        match map.get_mut(&session.id) {
            None => {
                map.insert(session.id.clone(), session);
            }
            Some(existing) => {
                let mut turns: BTreeMap<String, Turn> = existing
                    .turns
                    .drain(..)
                    .map(|t| (t.id.clone(), t))
                    .collect();
                for turn in session.turns {
                    match turns.get(&turn.id) {
                        Some(old) if turn_rank(old) > turn_rank(&turn) => {}
                        _ => {
                            turns.insert(turn.id.clone(), turn);
                        }
                    }
                }
                existing.turns = turns.into_values().collect();
                existing.turns.sort_by_key(|t| t.started_at);
                if existing.title.trim().is_empty() || existing.title == "New session" {
                    if !session.title.trim().is_empty() && session.title != "New session" {
                        existing.title = session.title;
                    }
                }
                existing.created_at = existing.created_at.min(session.created_at);
                existing.updated_at = existing.updated_at.max(session.updated_at);
            }
        }
    }
    let mut out: Vec<SessionRecord> = map.into_values().collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

fn write_sessions_file(path: &Path, sessions: &[SessionRecord]) -> Result<()> {
    let backup = path.with_file_name("sessions.json.bak");
    if path.is_file() {
        atomic_write(&backup, &std::fs::read_to_string(path)?)?;
    }
    let body = serde_json::to_string_pretty(sessions)?;
    atomic_write(path, &body)?;
    Ok(())
}

pub struct SessionStore {
    path: PathBuf,
    /// Sessions seen in the file, with their time then. One that is missing
    /// from the file later was deleted by another copy of the app.
    synced: BTreeMap<String, DateTime<Utc>>,
    pub sessions: Vec<SessionRecord>,
    pub warning: Option<String>,
}

impl SessionStore {
    pub fn open(config: &Config) -> Result<Self> {
        config.ensure_data_dirs()?;
        let path = config.data_dir().join("sessions.json");
        let mut store = Self {
            path,
            synced: BTreeMap::new(),
            sessions: Vec::new(),
            warning: None,
        };
        let _lock = lock_history(&store.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&store.path, &store.path.with_file_name("sessions.json.bak")] {
                if path.is_file() {
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
                }
            }
        }
        store.load()?;
        Ok(store)
    }

    /// In-memory fallback when the sessions file cannot be opened.
    pub fn memory(config: &Config) -> Self {
        Self {
            path: config.data_dir().join("sessions.json"),
            synced: BTreeMap::new(),
            sessions: Vec::new(),
            warning: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn quarantine_corrupt(&self) -> Result<PathBuf> {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let mut candidate = self
            .path
            .with_file_name(format!("sessions.json.corrupt-{stamp}"));
        let mut n = 1u32;
        while candidate.exists() {
            candidate = self
                .path
                .with_file_name(format!("sessions.json.corrupt-{stamp}-{n}"));
            n += 1;
        }
        std::fs::rename(&self.path, &candidate).context("could not preserve damaged history")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o600));
        }
        Ok(candidate)
    }

    fn load(&mut self) -> Result<()> {
        if !self.path.is_file() {
            return Ok(());
        }
        match read_sessions_file(&self.path) {
            Ok(mut sessions) => {
                for session in &mut sessions {
                    for turn in &mut session.turns {
                        if turn.status == "running"
                            && !turn
                                .owner_pid
                                .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists())
                        {
                            turn.status = "interrupted".into();
                            turn.error =
                                Some("Session was not finished when the app closed".into());
                            turn.ended_at = Some(Utc::now());
                        }
                    }
                }
                self.sessions = sessions;
                self.sort();
                self.mark_synced();
            }
            Err(err) => {
                if !err.is::<serde_json::Error>() {
                    return Err(err);
                }
                let corrupt = self.quarantine_corrupt()?;
                self.warning = Some(format!(
                    "Session history {} was damaged ({err:#}) and kept at {}",
                    self.path.display(),
                    corrupt.display()
                ));
                self.sessions = Vec::new();
            }
        }
        Ok(())
    }

    fn mark_synced(&mut self) {
        self.synced = self
            .sessions
            .iter()
            .map(|s| (s.id.clone(), s.updated_at))
            .collect();
    }

    /// Forget sessions another copy of the app deleted, unless they were
    /// changed here since the last save.
    fn drop_deleted_elsewhere(&mut self, disk: &[SessionRecord]) {
        let synced = &self.synced;
        self.sessions.retain(|s| {
            disk.iter().any(|d| d.id == s.id)
                || synced.get(&s.id).is_none_or(|seen| s.updated_at > *seen)
        });
    }

    /// Lock, reload, merge by session id and atomically replace the file.
    pub fn save(&mut self) -> Result<()> {
        let _lock = lock_history(&self.path)?;
        let existed = self.path.is_file();
        let disk = match read_sessions_file(&self.path) {
            Ok(v) => {
                if existed {
                    self.drop_deleted_elsewhere(&v);
                }
                v
            }
            Err(err) => {
                // Preserve a file that became damaged instead of overwriting it.
                if !err.is::<serde_json::Error>() {
                    return Err(err);
                }
                let corrupt = self.quarantine_corrupt()?;
                self.warning = Some(format!(
                    "Session history {} was damaged and kept at {}",
                    self.path.display(),
                    corrupt.display()
                ));
                Vec::new()
            }
        };
        let merged = merge_sessions(disk, self.sessions.clone());
        write_sessions_file(&self.path, &merged)?;
        self.sessions = merged;
        self.sort();
        self.mark_synced();
        Ok(())
    }

    fn sort(&mut self) {
        self.sessions
            .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    }

    pub fn create_session(&mut self, title: impl Into<String>) -> String {
        let session = SessionRecord::new(title);
        let id = session.id.clone();
        self.sessions.insert(0, session);
        self.sort();
        let _ = self.save();
        id
    }

    /// Create a session for a prompt and append its first running turn.
    pub fn start_turn(&mut self, session_id: Option<&str>, turn: Turn) -> Result<(String, String)> {
        let id = match session_id {
            Some(id) if self.sessions.iter().any(|s| s.id == id) => id.to_string(),
            _ => self.create_session("New session"),
        };
        let session = self
            .sessions
            .iter_mut()
            .find(|s| s.id == id)
            .expect("session exists");
        session.derive_title(&turn.prompt);
        let turn_id = turn.id.clone();
        session.turns.push(turn);
        session.touch();
        self.sort();
        self.save()?;
        Ok((id, turn_id))
    }

    pub fn find(&self, id: &str) -> Option<&SessionRecord> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut SessionRecord> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn latest(&self) -> Option<&SessionRecord> {
        self.sessions.first()
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let id = self.resolve_id(id).unwrap_or_else(|| id.to_string());
        let Ok(_lock) = lock_history(&self.path) else {
            return false;
        };
        let Ok(disk) = read_sessions_file(&self.path) else {
            return false;
        };
        self.drop_deleted_elsewhere(&disk);
        let mut merged = merge_sessions(disk, self.sessions.clone());
        let before = merged.len();
        merged.retain(|s| s.id != id);
        let changed = merged.len() != before;
        if changed {
            if write_sessions_file(&self.path, &merged).is_err() {
                return false;
            }
            self.remove_backup();
            self.sessions = merged;
            self.sort();
            self.mark_synced();
        }
        changed
    }

    pub fn clear(&mut self) {
        if let Ok(_lock) = lock_history(&self.path) {
            if read_sessions_file(&self.path).is_ok()
                && write_sessions_file(&self.path, &[]).is_ok()
            {
                self.remove_backup();
                self.sessions.clear();
                self.mark_synced();
            }
        }
    }

    /// Deleted sessions must not live on in the backup copy.
    fn remove_backup(&self) {
        let _ = std::fs::remove_file(self.path.with_file_name("sessions.json.bak"));
    }

    /// Resolve a full ID or unique prefix.
    pub fn resolve_id(&self, prefix: &str) -> Option<String> {
        if self.sessions.iter().any(|s| s.id == prefix) {
            return Some(prefix.to_string());
        }
        let matches: Vec<&SessionRecord> = self
            .sessions
            .iter()
            .filter(|s| s.id.starts_with(prefix))
            .collect();
        if matches.len() == 1 {
            Some(matches[0].id.clone())
        } else {
            None
        }
    }

    pub fn update_turn(&mut self, session_id: &str, turn_id: &str, f: impl FnOnce(&mut Turn)) {
        if let Some(session) = self.find_mut(session_id) {
            if let Some(turn) = session.turns.iter_mut().find(|t| t.id == turn_id) {
                f(turn);
            }
            session.touch();
        }
    }

    pub fn render_session(record: &SessionRecord) -> String {
        let mut out = String::new();
        out.push_str(&format!("# {}\n\n", record.title));
        out.push_str(&format!(
            "Session `{}` · created {} · updated {}\n\n",
            record.id,
            record
                .created_at
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M"),
            record
                .updated_at
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
        ));
        for turn in &record.turns {
            out.push_str(&format!(
                "## {}\n\n- **{}** · {} · {} · {}{}\n\n",
                turn.started_at
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S"),
                turn.model_label,
                turn.mode,
                turn.source,
                turn.outcome_label(),
                turn.duration_ms
                    .checked_div(1000)
                    .map(|s| format!(" · {s}s"))
                    .unwrap_or_default()
            ));
            if let Some(app) = &turn.private_app {
                out.push_str(&format!("- Target app: `{app}`\n\n"));
            }
            out.push_str(&format!("**Request:** {}\n\n", turn.prompt));
            if let Some(summary) = &turn.summary {
                out.push_str(&format!("**Result:** {}\n\n", summary));
            }
            if let Some(error) = &turn.error {
                out.push_str(&format!("**Error:** {}\n\n", error));
            }
            if !turn.lines.is_empty() {
                out.push_str("```text\n");
                for line in &turn.lines {
                    out.push_str(line);
                    out.push('\n');
                }
                out.push_str("```\n\n");
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_caps_lines() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m\r"), "red");
        let mut turn = Turn::new("hi", "text", "m", "Model", "dry-run", None, true);
        turn.push_line("ok");
        assert_eq!(turn.lines, vec!["ok"]);
    }

    #[test]
    fn session_store_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        let mut store = SessionStore::open(&cfg).unwrap();
        let turn = Turn::new(
            "open browser",
            "voice",
            "deepseek-flash-fast",
            "DeepSeek",
            "dry-run",
            None,
            true,
        );
        let (sid, tid) = store.start_turn(None, turn).unwrap();
        assert!(store.find(&sid).is_some());
        store.update_turn(&sid, &tid, |t| {
            t.status = "completed".into();
            t.summary = Some("Done".into());
        });
        store.save().unwrap();
        let mut reloaded = SessionStore::open(&cfg).unwrap();
        let session = reloaded.find(&sid).unwrap();
        assert_eq!(session.title, "open browser");
        assert_eq!(session.turns[0].status, "completed");
        assert!(reloaded.delete(&sid[..4]));
    }

    #[test]
    fn corrupt_history_is_preserved_and_warned() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        cfg.ensure_data_dirs().unwrap();
        let path = dir.path().join("sessions.json");
        std::fs::write(&path, "{broken json").unwrap();
        let store = SessionStore::open(&cfg).unwrap();
        assert!(store.sessions.is_empty());
        let warning = store.warning.expect("corruption warning");
        let corrupt = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("sessions.json.corrupt-"))
                    .unwrap_or(false)
            })
            .expect("corrupt file kept");
        assert_eq!(std::fs::read_to_string(&corrupt).unwrap(), "{broken json");
        assert!(warning.contains("corrupt-"), "{warning}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            let file_mode = std::fs::metadata(&corrupt).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            assert_eq!(
                std::fs::metadata(&path)
                    .ok()
                    .map(|m| m.permissions().mode() & 0o777),
                None
            );
        }
    }

    #[test]
    fn concurrent_writer_preserves_active_turn_and_respects_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: Some(dir.path().to_path_buf()),
            ..Config::default()
        };
        let mut a = SessionStore::open(&cfg).unwrap();
        let (id, _) = a
            .start_turn(
                None,
                Turn::new("hello", "text", "test", "Test", "dry-run", None, true),
            )
            .unwrap();
        let mut b = SessionStore::open(&cfg).unwrap();
        assert!(b.find(&id).unwrap().active_turn().is_some());
        let other = b.create_session("new");
        a.save().unwrap();
        assert!(a.find(&other).is_some());
        assert!(b.delete(&other));
        a.save().unwrap();
        assert!(a.find(&other).is_none());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("sessions.json.bak"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn deleted_sessions_stay_deleted_in_other_copies_and_backups() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        let turn = |p: &str| Turn::new(p, "text", "m", "Model", "dry-run", None, true);
        let mut first = SessionStore::open(&cfg).unwrap();
        let (gone, _) = first.start_turn(None, turn("secret one")).unwrap();
        let (busy, busy_turn) = first.start_turn(None, turn("still running")).unwrap();
        let mut second = SessionStore::open(&cfg).unwrap();
        second.clear();
        assert!(!dir.path().join("sessions.json.bak").exists());
        // The first copy is still working on one of them, so only that stays.
        std::thread::sleep(std::time::Duration::from_millis(5));
        first.update_turn(&busy, &busy_turn, |t| t.status = "completed".into());
        first.save().unwrap();
        let after = SessionStore::open(&cfg).unwrap();
        assert!(after.find(&gone).is_none());
        assert!(after.find(&busy).is_some());
    }

    #[test]
    fn simulated_runs_are_not_called_done() {
        let mut turn = Turn::new("open it", "text", "m", "Model", "dry-run", None, false);
        turn.status = "completed".into();
        assert_eq!(turn.outcome_label(), "Done"); // a plain answer
        turn.push_line("c_000000000002 ok=true ");
        assert!(turn.is_simulated());
        assert_eq!(turn.outcome_label(), "Simulated - nothing was changed");
        turn.mode = "background".into();
        assert_eq!(turn.outcome_label(), "Done");
        turn.fake = true;
        assert!(turn.is_simulated());
    }

    #[test]
    fn saves_merge_sessions_created_by_another_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.data_dir = Some(dir.path().to_path_buf());
        let mut first = SessionStore::open(&cfg).unwrap();
        let mut second = SessionStore::open(&cfg).unwrap();
        let turn_a = Turn::new("a", "text", "m", "Model", "dry-run", None, true);
        let (sid_a, _) = first.start_turn(None, turn_a).unwrap();
        let turn_b = Turn::new("b", "text", "m", "Model", "dry-run", None, true);
        let (sid_b, _) = second.start_turn(None, turn_b).unwrap();
        // Second save must preserve the session written by the first copy.
        second.save().unwrap();
        let reloaded = SessionStore::open(&cfg).unwrap();
        assert!(reloaded.find(&sid_a).is_some());
        assert!(reloaded.find(&sid_b).is_some());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(reloaded.path())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
}
