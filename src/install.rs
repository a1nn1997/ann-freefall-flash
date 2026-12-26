//! Linux desktop installation for Ann Voice Agent.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::{home_dir, xdg_data_home};

const ICON_PNG: &[u8] = include_bytes!("../assets/ann-voice-agent.png");
const DESKTOP_FILE_NAME: &str = "ann-voice-agent.desktop";
const LEGACY_DESKTOP_FILE_NAMES: &[&str] =
    &["flash-freefall.desktop", "ann-freefall-flash.desktop"];
const APP_NAME: &str = "Ann Voice Agent";
const ICON_NAME: &str = "ann-voice-agent";

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub terminal: bool,
    pub bin_dir: Option<PathBuf>,
    pub desktop_dir: Option<PathBuf>,
    pub icon_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallReport {
    pub binary: PathBuf,
    pub ui_binary: Option<PathBuf>,
    pub desktop_file: PathBuf,
    pub icon: PathBuf,
    pub launch_mode: String,
}

fn default_bin_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANN_BIN_DIR")
        .or_else(|| std::env::var_os("FREEFALL_UI_BIN_DIR"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(dir);
    }
    home_dir().join(".local/bin")
}

fn default_desktop_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANN_DESKTOP_DIR")
        .or_else(|| std::env::var_os("FREEFALL_UI_DESKTOP_DIR"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(dir);
    }
    xdg_data_home().join("applications")
}

fn default_icon_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANN_ICON_DIR")
        .or_else(|| std::env::var_os("FREEFALL_UI_ICON_DIR"))
        .filter(|v| !v.is_empty())
    {
        return PathBuf::from(dir);
    }
    xdg_data_home().join("icons/hicolor/512x512/apps")
}

fn quote_exec_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || "\"'\\><~|&;$*?#()`".contains(c));
    if !needs_quotes {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    for ch in arg.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub fn desktop_entry(binary: &Path, use_ui: bool, terminal: bool) -> String {
    let mut parts = vec![quote_exec_arg(&binary.to_string_lossy())];
    if use_ui {
        parts.push("ui".into());
    }
    let exec = parts.join(" ");
    let terminal_flag = terminal;
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={APP_NAME}\n\
         GenericName=Voice Desktop Agent\n\
         Comment=Talk, it clicks — vendor-neutral voice-first desktop agent with OpenAI-compatible models\n\
         Exec={exec}\n\
         Icon={ICON_NAME}\n\
         Terminal={terminal_flag}\n\
         Categories=Utility;Accessibility;\n\
         Keywords=voice;agent;desktop;automation;openai-compatible;ollama;\n\
         StartupNotify=false\n\
         StartupWMClass=freefall-ui\n"
    )
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

fn copy_binary(src: &Path, dest: &Path) -> Result<bool> {
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(src), std::fs::canonicalize(dest)) {
        if a == b {
            return Ok(false);
        }
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(src, dest)
        .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(dest)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(dest, perms)?;
    }
    Ok(true)
}

fn sibling_ui_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    let ui = parent.join(exe_name("freefall-ui"));
    if ui.is_file() {
        return Some(ui);
    }
    let cli = parent.join(exe_name("flashfreefall"));
    if exe.file_name().map(|n| n == "freefall-ui") == Some(true) && cli.is_file() {
        return None;
    }
    None
}

const FREEFALL_ENTRY: &str = "ai.freefall.app.desktop";

/// GNOME only gives a stop shortcut to a program whose app entry is
/// installed, and it ignores an entry whose program it cannot find: the
/// desktop's PATH may lack ~/.local/bin, so this one names the full path.
/// Freefall's own entry, if a system package installed one, is left to win.
pub fn ensure_freefall_entry() -> Result<()> {
    let system = ["/usr/share", "/usr/local/share"].map(PathBuf::from);
    if system
        .iter()
        .any(|d| d.join("applications").join(FREEFALL_ENTRY).is_file())
    {
        return Ok(());
    }
    let path = xdg_data_home().join("applications").join(FREEFALL_ENTRY);
    let entry = freefall_entry(&std::env::current_exe()?);
    match std::fs::read_to_string(&path) {
        Ok(old) if old == entry => return Ok(()),
        // Not one this app wrote: keep it.
        Ok(old) if !old.contains("NoDisplay=true") => return Ok(()),
        _ => {}
    }
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
    std::fs::write(&path, entry).with_context(|| format!("creating {FREEFALL_ENTRY}"))
}

fn freefall_entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Freefall\nExec=\"{}\"\nNoDisplay=true\n",
        program.display()
    )
}

pub fn install(opts: &InstallOptions) -> Result<InstallReport> {
    let bin_dir = opts.bin_dir.clone().unwrap_or_else(default_bin_dir);
    let desktop_dir = opts.desktop_dir.clone().unwrap_or_else(default_desktop_dir);
    let icon_dir = opts.icon_dir.clone().unwrap_or_else(default_icon_dir);
    let exe = std::env::current_exe().context("resolving current executable")?;

    let cli_src = if exe
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.contains("ui"))
        .unwrap_or(false)
    {
        exe.parent()
            .map(|p| p.join(exe_name("flashfreefall")))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| exe.clone())
    } else {
        exe.clone()
    };
    let cli_dest = bin_dir.join(exe_name("flashfreefall"));
    copy_binary(&cli_src, &cli_dest)?;

    let ui_src = if exe.file_name().and_then(|n| n.to_str()) == Some(&exe_name("freefall-ui")) {
        Some(exe.clone())
    } else {
        sibling_ui_binary()
    };
    let ui_dest = ui_src
        .as_ref()
        .map(|_| bin_dir.join(exe_name("freefall-ui")));
    let mut ui_binary = None;
    if let (Some(src), Some(dest)) = (ui_src.as_ref(), ui_dest.as_ref()) {
        copy_binary(src, dest)?;
        ui_binary = Some(dest.clone());
    }

    let have_ui = ui_binary.is_some() && !opts.terminal;
    let launcher_bin = if have_ui {
        ui_binary.clone().unwrap_or_else(|| cli_dest.clone())
    } else {
        cli_dest.clone()
    };
    let entry = desktop_entry(&launcher_bin, false, !have_ui);
    std::fs::create_dir_all(&desktop_dir)?;
    let desktop_file = desktop_dir.join(DESKTOP_FILE_NAME);
    std::fs::write(&desktop_file, entry)?;

    std::fs::create_dir_all(&icon_dir)?;
    let icon = icon_dir.join(format!("{ICON_NAME}.png"));
    std::fs::write(&icon, ICON_PNG)?;

    // Clean up previous launcher names/icons if present.
    for legacy in LEGACY_DESKTOP_FILE_NAMES {
        let _ = std::fs::remove_file(desktop_dir.join(legacy));
    }
    for legacy_icon in [
        xdg_data_home().join("icons/hicolor/scalable/apps/flash-freefall.svg"),
        icon_dir.join("ann-freefall-flash.png"),
    ] {
        let _ = std::fs::remove_file(legacy_icon);
    }

    // Best-effort launcher database refresh.
    let _ = std::process::Command::new("update-desktop-database")
        .arg(&desktop_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    Ok(InstallReport {
        binary: cli_dest,
        ui_binary,
        desktop_file,
        icon,
        launch_mode: if have_ui { "ui" } else { "terminal" }.into(),
    })
}

pub fn uninstall(opts: &InstallOptions) -> Result<Vec<PathBuf>> {
    let bin_dir = opts.bin_dir.clone().unwrap_or_else(default_bin_dir);
    let desktop_dir = opts.desktop_dir.clone().unwrap_or_else(default_desktop_dir);
    let icon_dir = opts.icon_dir.clone().unwrap_or_else(default_icon_dir);
    let targets = [
        desktop_dir.join(DESKTOP_FILE_NAME),
        desktop_dir.join(LEGACY_DESKTOP_FILE_NAMES[0]),
        desktop_dir.join(LEGACY_DESKTOP_FILE_NAMES[1]),
        icon_dir.join(format!("{ICON_NAME}.png")),
        icon_dir.join("ann-freefall-flash.png"),
        xdg_data_home().join("icons/hicolor/scalable/apps/flash-freefall.svg"),
        bin_dir.join(exe_name("flashfreefall")),
        bin_dir.join(exe_name("freefall-ui")),
    ];
    let mut removed = Vec::new();
    for target in targets {
        match std::fs::remove_file(&target) {
            Ok(()) => removed.push(target),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}", target.display())),
        }
    }
    let _ = std::process::Command::new("update-desktop-database")
        .arg(&desktop_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_variants() {
        let gui = desktop_entry(Path::new("/home/me/.local/bin/freefall-ui"), false, false);
        assert!(gui.contains("Name=Ann Voice Agent\n"));
        assert!(gui.contains("Exec=/home/me/.local/bin/freefall-ui\n"));
        assert!(gui.contains("Icon=ann-voice-agent\n"));
        assert!(gui.contains("Terminal=false\n"));
        let term = desktop_entry(Path::new("/home/me/.local/bin/flashfreefall"), false, true);
        assert!(term.contains("Terminal=true\n"));
    }

    #[test]
    fn icon_is_png() {
        assert_eq!(&ICON_PNG[..8], b"\x89PNG\r\n\x1a\n");
        assert!(ICON_PNG.len() > 10_000);
    }
}
