//! Command-line interface for the Ann Voice Agent (`flashfreefall` binary)
//! and the `freefall-ui` desktop entry point. One shared config and engine
//! power the slash-command REPL, non-interactive `run`, voice mode, sessions,
//! models, doctor, config, install and UI subcommands.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::config::Config;
use crate::diagnostics::{print_checks, CheckStatus};
use crate::engine::{Engine, TaskEvent, TaskOptions, TaskResult};
use crate::history::{SessionStore, Turn};
use crate::install::{self, InstallOptions};
use crate::model_presets::{find_model_preset, resolve_model_preset, MODEL_PRESETS};
use crate::voice::FileRemovalGuard;

fn open_session_store(cfg: &Config) -> Result<SessionStore> {
    let store = SessionStore::open(cfg)?;
    if let Some(warning) = &store.warning {
        eprintln!("{warning}");
    }
    Ok(store)
}

#[derive(Parser, Debug)]
#[command(
    name = "flashfreefall",
    version,
    about = "Ann Voice Agent — vendor-neutral voice-first desktop agent CLI with OpenAI-compatible models"
)]
struct Cli {
    /// Path to a JSON config file
    #[arg(long, global = true, env = "ANN_CONFIG")]
    config: Option<PathBuf>,
    /// Model preset id or alias (qwen, gemma, phi, custom, or a hosted preset)
    #[arg(short = 'm', long, global = true)]
    model: Option<String>,
    /// Desktop mode: dry-run, guide, background or drive (asks before each request)
    #[arg(long, global = true)]
    mode: Option<String>,
    /// Target app for background mode
    #[arg(long, global = true)]
    private: Option<String>,
    /// Use simulated screen/backends (offline demo and tests)
    #[arg(long, global = true)]
    fake: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Parser, Debug)]
#[command(
    name = "freefall-ui",
    version,
    about = "Ann Voice Agent desktop window"
)]
struct UiCli {
    #[arg(long, env = "ANN_CONFIG")]
    config: Option<PathBuf>,
    #[arg(short = 'm', long)]
    model: Option<String>,
    #[arg(long)]
    mode: Option<String>,
    #[arg(long)]
    private: Option<String>,
    #[arg(long)]
    fake: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Interactive voice/text shell (default)
    #[command(alias = "shell")]
    Repl,
    /// Run one request non-interactively
    Run {
        /// Request text (positional words are joined)
        #[arg(value_name = "MESSAGE")]
        message: Vec<String>,
        /// Request text (alternative to positional message)
        #[arg(long)]
        text: Option<String>,
        /// Open requested websites and apps without asking first
        #[arg(long)]
        yes: bool,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
    /// Push-to-talk voice mode: Enter starts recording, Enter again transcribes
    Voice {
        /// Run one voice command and exit
        #[arg(long)]
        once: bool,
        /// Transcribe only without sharing the screen or running a task
        #[arg(long)]
        transcribe_only: bool,
        /// Transcribe a WAV file only and exit
        #[arg(long, value_name = "WAV")]
        check_audio: Option<PathBuf>,
    },
    /// List selectable model presets
    Models {
        #[arg(long)]
        json: bool,
    },
    /// Check permissions, paths, model gateway, voices and models
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Manage persisted sessions
    Sessions {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Show or update configuration
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    /// Open the desktop UI
    Ui,
    /// Install `flashfreefall`, `freefall-ui` and a desktop launcher
    Install {
        /// Launch the interactive CLI in a terminal instead of the UI
        #[arg(long)]
        terminal: bool,
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        #[arg(long)]
        desktop_dir: Option<PathBuf>,
        #[arg(long)]
        icon_dir: Option<PathBuf>,
    },
    /// Remove installed binaries, launcher and icon
    Uninstall,
}

#[derive(Subcommand, Debug)]
enum SessionCommand {
    /// List sessions, newest first
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show one session
    Show { id: String },
    /// Delete a session
    Delete { id: String },
    /// Delete every session
    Clear,
    /// Export a session as Markdown
    Export {
        id: String,
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
    },
    /// Print the sessions.json path
    Path,
}

#[derive(Subcommand, Debug)]
enum ConfigCommand {
    /// Print effective configuration
    Show,
    /// Print the config file path
    Path,
    /// Set a key (model, mode, private_app, fake, timeout, ports, theme, ...)
    Set { key: String, value: String },
}

fn legacy_config_env() -> Option<PathBuf> {
    std::env::var_os("FREEFALL_UI_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn main_entry_inner() -> i32 {
    let mut cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => {
            err.print().ok();
            return if err.use_stderr() { 2 } else { 0 };
        }
    };
    if cli.config.is_none() {
        cli.config = legacy_config_env();
    }
    match run_cli(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            1
        }
    }
}

pub fn main_entry() {
    std::process::exit(main_entry_inner());
}

pub fn ui_main_entry() {
    let mut cli = match UiCli::try_parse() {
        Ok(cli) => cli,
        Err(err) => {
            err.print().ok();
            std::process::exit(if err.use_stderr() { 2 } else { 0 });
        }
    };
    if cli.config.is_none() {
        cli.config = legacy_config_env();
    }
    let mut cfg = match Config::load(cli.config.as_deref()) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("error: {err:#}");
            std::process::exit(1);
        }
    };
    if let Err(err) = apply_overrides(&mut cfg, cli.model, cli.mode, cli.private, cli.fake) {
        eprintln!("error: {err:#}");
        std::process::exit(2);
    }
    #[cfg(feature = "ui")]
    {
        if let Err(err) = crate::ui::run(cfg) {
            eprintln!("error: {err:#}");
            std::process::exit(1);
        }
    }
    #[cfg(not(feature = "ui"))]
    {
        eprintln!("error: this build has no desktop UI; rebuild with default features");
        std::process::exit(2);
    }
}

fn apply_overrides(
    cfg: &mut Config,
    model: Option<String>,
    mode: Option<String>,
    private: Option<String>,
    fake: bool,
) -> Result<()> {
    if let Some(model) = model {
        cfg.set_model(&model)?;
    }
    if let Some(mode) = mode {
        let mode = mode.trim().to_ascii_lowercase();
        if !crate::config::is_mode(&mode) {
            bail!("mode must be dry-run, guide, background or drive");
        }
        cfg.mode = mode;
    }
    if let Some(private) = private {
        cfg.private_app = if private.trim().is_empty() {
            None
        } else {
            Some(private.trim().to_string())
        };
    }
    if fake {
        cfg.fake = true;
    }
    cfg.validate()
}

fn run_cli(cli: Cli) -> Result<i32> {
    let mut cfg = Config::load(cli.config.as_deref())?;
    apply_overrides(&mut cfg, cli.model, cli.mode, cli.private, cli.fake)?;
    match cli.command.unwrap_or(Commands::Repl) {
        Commands::Repl => run_repl(cfg),
        Commands::Run {
            message,
            text,
            json,
            yes,
        } => cmd_run(cfg, message, text, json, yes),
        Commands::Voice {
            once,
            transcribe_only,
            check_audio,
        } => cmd_voice(cfg, once, transcribe_only, check_audio),
        Commands::Models { json } => cmd_models(&cfg, json),
        Commands::Doctor { json } => cmd_doctor(&cfg, json),
        Commands::Sessions { command } => cmd_sessions(&cfg, command),
        Commands::Config { command } => cmd_config(cfg, command),
        Commands::Ui => cmd_ui(cfg),
        Commands::Install {
            terminal,
            bin_dir,
            desktop_dir,
            icon_dir,
        } => {
            let report = install::install(&InstallOptions {
                terminal,
                bin_dir,
                desktop_dir,
                icon_dir,
            })?;
            println!("Installed Ann Voice Agent:");
            println!("  CLI:     {}", report.binary.display());
            if let Some(ui) = &report.ui_binary {
                println!("  UI:      {}", ui.display());
            }
            println!("  Launcher: {}", report.desktop_file.display());
            println!("  Icon:    {}", report.icon.display());
            println!("  Launch:  {}", report.launch_mode);
            Ok(0)
        }
        Commands::Uninstall => {
            let removed = install::uninstall(&InstallOptions::default())?;
            if removed.is_empty() {
                println!("Nothing installed for Ann Voice Agent.");
            } else {
                for path in removed {
                    println!("Removed {}", path.display());
                }
            }
            Ok(0)
        }
    }
}

fn cmd_ui(cfg: Config) -> Result<i32> {
    #[cfg(feature = "ui")]
    {
        crate::ui::run(cfg)?;
        Ok(0)
    }
    #[cfg(not(feature = "ui"))]
    {
        let _ = cfg;
        bail!("this binary was built without the desktop UI; rebuild with default features")
    }
}

fn cmd_models(cfg: &Config, json: bool) -> Result<i32> {
    let selected = cfg.selected_model_id();
    if json {
        let list: Vec<_> = MODEL_PRESETS
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "label": p.label,
                    "model": p.model,
                    "provider": p.provider.label(),
                    "context_window_tokens": p.context_window_tokens,
                    "vision_capable": p.vision_capable,
                    "detail": p.detail,
                    "selected": p.id == selected,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(0);
    }
    println!("Selectable models ({}):", MODEL_PRESETS.len());
    for p in MODEL_PRESETS {
        let mark = if p.id == selected { "*" } else { " " };
        println!(" {mark} {:<22} {}", p.id, p.label);
        println!("      {:<22} {}", p.model, p.detail);
    }
    println!("\nUse `flashfreefall --model <id>` or `/model <id>` in the shell.");
    Ok(0)
}

fn cmd_doctor(cfg: &Config, json: bool) -> Result<i32> {
    let engine = Engine::new(cfg.clone());
    let checks = engine.doctor();
    let failed = checks.iter().any(|c| c.status == CheckStatus::Fail);
    if json {
        println!("{}", serde_json::to_string_pretty(&checks)?);
    } else {
        println!("Ann Voice Agent doctor");
        println!("  model: {}", cfg.model_label());
        println!();
        print_checks(&checks);
    }
    engine.shutdown();
    Ok(if failed { 1 } else { 0 })
}

fn cmd_sessions(cfg: &Config, command: SessionCommand) -> Result<i32> {
    let mut store = open_session_store(cfg)?;
    match command {
        SessionCommand::List { json: as_json } => {
            if as_json {
                println!("{}", serde_json::to_string_pretty(&store.sessions)?);
            } else if store.sessions.is_empty() {
                println!("No sessions yet.");
            } else {
                for s in &store.sessions {
                    println!(
                        "  {}  {:<48} {} turns  {}",
                        s.id,
                        truncate(&s.title, 48),
                        s.turns.len(),
                        s.updated_at
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                    );
                }
            }
        }
        SessionCommand::Show { id } => {
            let sid = store.resolve_id(&id).unwrap_or_else(|| id.clone());
            let Some(session) = store.find(&sid) else {
                bail!("session `{sid}` not found");
            };
            print!("{}", SessionStore::render_session(session));
        }
        SessionCommand::Delete { id } => {
            let sid = store.resolve_id(&id).unwrap_or_else(|| id.clone());
            if store.delete(&sid) {
                println!("Deleted {sid}");
            } else {
                bail!("session `{id}` not found");
            }
        }
        SessionCommand::Clear => {
            store.clear();
            println!("Cleared all sessions.");
        }
        SessionCommand::Export { id, output } => {
            let sid = store.resolve_id(&id).unwrap_or_else(|| id.clone());
            let Some(session) = store.find(&sid) else {
                bail!("session `{sid}` not found");
            };
            let body = SessionStore::render_session(session);
            match output {
                Some(path) => {
                    std::fs::write(&path, body)?;
                    println!("Exported {} to {}", sid, path.display());
                }
                None => print!("{body}"),
            }
        }
        SessionCommand::Path => println!("{}", store.path().display()),
    }
    Ok(0)
}

fn cmd_config(mut cfg: Config, command: Option<ConfigCommand>) -> Result<i32> {
    match command.unwrap_or(ConfigCommand::Show) {
        ConfigCommand::Show => {
            let mut value = serde_json::to_value(&cfg)?;
            if let Some(obj) = value.as_object_mut() {
                obj.insert(
                    "config_path".into(),
                    json!(cfg.config_file_path().to_string_lossy()),
                );
                obj.insert(
                    "data_dir_effective".into(),
                    json!(cfg.data_dir().to_string_lossy()),
                );
            }
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        ConfigCommand::Path => println!("{}", cfg.config_file_path().display()),
        ConfigCommand::Set { key, value } => {
            cfg.set_key(&key, &value)?;
            let path = cfg.save()?;
            println!("Set {key} = {value} in {}", path.display());
        }
    }
    Ok(0)
}

fn cmd_run(
    cfg: Config,
    message: Vec<String>,
    text: Option<String>,
    as_json: bool,
    yes: bool,
) -> Result<i32> {
    let mut cfg = cfg;
    let prompt = text
        .or_else(|| {
            let joined = message.join(" ").trim().to_string();
            (!joined.is_empty()).then_some(joined)
        })
        .ok_or_else(|| anyhow::anyhow!("no request text; pass MESSAGE or --text"))?;
    let engine = Engine::new(cfg.clone());
    let mut store = open_session_store(&cfg)?;
    let mut session_id = None;
    let opts = TaskOptions::from_config(&cfg);
    let launched = try_launch(
        &engine,
        &mut store,
        &mut session_id,
        &opts,
        &prompt,
        "text",
        yes,
    )?;
    let direct = launched.is_some();
    let result = match launched {
        Some(result) => result,
        None => {
            if !ensure_provider_consent(&mut cfg, &engine, &opts)? {
                engine.shutdown();
                return Ok(1);
            }
            execute_task(
                &engine,
                &mut store,
                &mut session_id,
                &opts,
                &prompt,
                "text",
                !as_json,
            )?
        }
    };
    let simulated = session_id
        .as_deref()
        .and_then(|id| store.find(id))
        .and_then(|s| s.turns.last())
        .is_some_and(Turn::is_simulated);
    if as_json {
        let value = json!({
            "success": result.success,
            "simulated": simulated,
            "exit_code": result.exit_code,
            "summary": result.summary,
            "error": result.error,
            "cancelled": result.cancelled,
            "timed_out": result.timed_out,
            "duration_ms": result.duration_ms,
            "lines": result.lines,
            "model_id": opts.model_id,
            "model_label": cfg.selected_model().label,
            "mode": if direct { crate::engine::DIRECT_MODE } else { opts.mode.as_str() },
            "private_app": opts.private_app,
            "fake": opts.fake,
            "session_id": session_id,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println_task_result(&result);
    }
    engine.shutdown();
    Ok(if result.success { 0 } else { 1 })
}

fn cmd_voice(
    cfg: Config,
    once: bool,
    transcribe_only: bool,
    check_audio: Option<PathBuf>,
) -> Result<i32> {
    let mut cfg = cfg;
    let engine = Engine::new(cfg.clone());
    if let Some(wav) = check_audio {
        let text = engine.transcribe_file(&wav)?;
        println!("{text}");
        engine.shutdown();
        return Ok(0);
    }
    if !std::io::stdin().is_terminal() {
        bail!("Run in an interactive terminal.");
    }
    let mut store = open_session_store(&cfg)?;
    let mut session_id = None;
    let mut opts = TaskOptions::from_config(&cfg);
    println!("Ann Voice Agent ready. Enter starts recording; Enter again stops. Ctrl+C exits.");
    println!(
        "Model: {} | Mode: {}{}",
        cfg.model_label(),
        opts.mode,
        opts.private_app
            .as_ref()
            .map(|a| format!(" | Target: {a}"))
            .unwrap_or_default()
    );
    let mut last_code = 0;
    loop {
        let line = read_line("Press Enter to speak... ")?;
        if line.is_none() {
            break;
        }
        match voice_once(
            &mut cfg,
            &engine,
            &mut store,
            &mut session_id,
            &mut opts,
            transcribe_only,
        ) {
            Ok(Some(result)) => {
                last_code = if result.success { 0 } else { 1 };
                if once {
                    break;
                }
            }
            Ok(None) => {
                if once {
                    break;
                }
            }
            Err(err) => {
                eprintln!("Voice input failed: {err:#}");
                last_code = 1;
                if once {
                    break;
                }
            }
        }
    }
    engine.shutdown();
    Ok(last_code)
}

fn run_repl(mut cfg: Config) -> Result<i32> {
    let engine = Engine::new(cfg.clone());
    let mut store = open_session_store(&cfg)?;
    let mut session_id: Option<String> = None;
    let mut opts = TaskOptions::from_config(&cfg);
    print_banner(&cfg, &store, session_id.as_deref());
    let mut last_code = 0;
    loop {
        let Some(line) = read_line("ff> ")? else {
            break;
        };
        let text = line.trim();
        if text.is_empty() {
            match voice_once(
                &mut cfg,
                &engine,
                &mut store,
                &mut session_id,
                &mut opts,
                false,
            ) {
                Ok(Some(res)) => last_code = if res.success { 0 } else { 1 },
                Ok(None) => {}
                Err(err) => eprintln!("Voice input failed: {err:#}"),
            }
            continue;
        }
        if matches!(text, "exit" | "quit" | "/exit" | "/quit" | "/q") {
            break;
        }
        if text == "help" || text == "?" || text == "/help" {
            print_help();
            continue;
        }
        if let Some(shell_cmd) = text.strip_prefix('!') {
            let status = std::process::Command::new("sh")
                .arg("-lc")
                .arg(shell_cmd)
                .status()?;
            if !status.success() {
                eprintln!("(exit {})", status.code().unwrap_or(-1));
            }
            continue;
        }
        if let Some(rest) = text.strip_prefix('/') {
            let (cmd, arg) = match rest.split_once(char::is_whitespace) {
                Some((c, a)) => (c, a.trim()),
                None => (rest, ""),
            };
            match cmd {
                "help" => print_help(),
                "models" => {
                    for p in MODEL_PRESETS {
                        let mark = if p.id == cfg.selected_model_id() {
                            "*"
                        } else {
                            " "
                        };
                        println!(" {mark} {:<22} {} — {}", p.id, p.label, p.detail);
                    }
                }
                "model" => {
                    if arg.is_empty() {
                        println!(
                            "Model: {} ({})",
                            cfg.selected_model().label,
                            cfg.selected_model_id()
                        );
                    } else {
                        match cfg.set_model(arg) {
                            Ok(()) => {
                                save_and_apply(&mut cfg, &engine)?;
                                opts.model_id = cfg.selected_model_id().to_string();
                                println!(
                                    "Model switched to {} ({})",
                                    cfg.selected_model().label,
                                    cfg.model
                                );
                            }
                            Err(err) => eprintln!("{err:#}"),
                        }
                    }
                }
                "mode" => {
                    if arg.is_empty() {
                        println!("Mode: {}", cfg.mode);
                    } else {
                        let mode = arg.to_ascii_lowercase();
                        if crate::config::is_mode(&mode) {
                            cfg.mode = mode;
                            save_and_apply(&mut cfg, &engine)?;
                            opts.mode = cfg.mode.clone();
                            println!("Mode: {}", cfg.mode);
                            if cfg.mode == "background" && opts.private_app.is_none() {
                                println!("  Background mode needs a target app: /target <app>");
                            }
                        } else {
                            eprintln!("Mode must be dry-run, guide, background or drive");
                        }
                    }
                }
                "target" | "private" => {
                    if arg.is_empty() {
                        println!(
                            "Target app: {}",
                            cfg.private_app.as_deref().unwrap_or("(none)")
                        );
                    } else if matches!(arg.to_ascii_lowercase().as_str(), "off" | "none" | "clear")
                    {
                        cfg.private_app = None;
                        save_and_apply(&mut cfg, &engine)?;
                        opts.private_app = None;
                        println!("Target app cleared");
                    } else {
                        cfg.private_app = Some(arg.to_string());
                        save_and_apply(&mut cfg, &engine)?;
                        opts.private_app = Some(arg.to_string());
                        println!("Target app: {arg}");
                    }
                }
                "fake" => {
                    if arg.is_empty() {
                        println!("Fake demo mode: {}", if opts.fake { "on" } else { "off" });
                    } else {
                        let on = matches!(
                            arg.to_ascii_lowercase().as_str(),
                            "on" | "1" | "true" | "yes"
                        );
                        let off = matches!(
                            arg.to_ascii_lowercase().as_str(),
                            "off" | "0" | "false" | "no"
                        );
                        if on || off {
                            opts.fake = on;
                            cfg.fake = on;
                            save_and_apply(&mut cfg, &engine)?;
                            println!("Fake demo mode: {}", if on { "on" } else { "off" });
                        } else {
                            eprintln!("Use /fake on or /fake off");
                        }
                    }
                }
                "status" => print_status(&cfg, &engine, &opts, session_id.as_deref()),
                "doctor" => print_checks(&engine.doctor()),
                "sessions" => {
                    if store.sessions.is_empty() {
                        println!("No sessions yet.");
                    }
                    for s in &store.sessions {
                        let mark = if session_id.as_deref() == Some(s.id.as_str()) {
                            "*"
                        } else {
                            " "
                        };
                        println!(
                            " {mark} {}  {:<46} {} turns  {}",
                            s.id,
                            truncate(&s.title, 46),
                            s.turns.len(),
                            s.updated_at
                                .with_timezone(&chrono::Local)
                                .format("%m-%d %H:%M")
                        );
                    }
                }
                "session" | "resume" => {
                    if arg.is_empty() {
                        println!("Usage: /resume <id-prefix>");
                    } else if let Some(id) = store.resolve_id(arg) {
                        session_id = Some(id.clone());
                        if let Some(s) = store.find(&id) {
                            println!("Resumed {} — {}", s.id, s.title);
                        }
                    } else {
                        eprintln!("No unique session matches `{arg}`");
                    }
                }
                "new" | "clear" => {
                    session_id = None;
                    println!("New session. History: {}", store.path().display());
                }
                "history" => match session_id.as_deref().and_then(|id| store.find(id)) {
                    Some(s) => print!("{}", SessionStore::render_session(s)),
                    None => println!("No active session yet."),
                },
                "export" => match session_id.as_deref().and_then(|id| store.find(id)) {
                    Some(s) => {
                        let body = SessionStore::render_session(s);
                        if arg.is_empty() {
                            print!("{body}");
                        } else if let Err(err) = std::fs::write(arg, body) {
                            eprintln!("Export failed: {err}");
                        } else {
                            println!("Exported to {arg}");
                        }
                    }
                    None => eprintln!("No active session yet."),
                },
                "check-audio" => {
                    if arg.is_empty() {
                        eprintln!("Usage: /check-audio <file.wav>");
                    } else {
                        match engine.transcribe_file(PathBuf::from(arg).as_path()) {
                            Ok(text) => println!("{text}"),
                            Err(err) => eprintln!("Transcription failed: {err:#}"),
                        }
                    }
                }
                "config" => {
                    if arg.is_empty() || arg == "show" {
                        println!("{}", serde_json::to_string_pretty(&cfg)?);
                    } else if let Some(rest) = arg.strip_prefix("set ") {
                        let mut parts = rest.splitn(2, char::is_whitespace);
                        let key = parts.next().unwrap_or("");
                        let value = parts.next().unwrap_or("");
                        match cfg.set_key(key, value) {
                            Ok(()) => {
                                save_and_apply(&mut cfg, &engine)?;
                                opts = TaskOptions::from_config(&cfg);
                                println!("Set {key} = {value}");
                            }
                            Err(err) => eprintln!("{err:#}"),
                        }
                    } else {
                        println!("Usage: /config show | /config set <key> <value>");
                    }
                }
                "install" => {
                    let terminal = arg.contains("terminal");
                    match install::install(&InstallOptions {
                        terminal,
                        ..Default::default()
                    }) {
                        Ok(report) => println!(
                            "Installed {} and {}",
                            report.binary.display(),
                            report
                                .ui_binary
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "(no ui binary)".into())
                        ),
                        Err(err) => eprintln!("Install failed: {err:#}"),
                    }
                }
                "ui" => {
                    engine.shutdown();
                    match cmd_ui(cfg.clone()) {
                        Ok(_) => {}
                        Err(err) => eprintln!("UI failed: {err:#}"),
                    }
                    break;
                }
                "voice" => {
                    // `/voice` and `/voice --once` are shortcuts for the standalone loop.
                    let once = arg.contains("once");
                    engine.shutdown();
                    let code = cmd_voice(cfg.clone(), once, false, None)?;
                    return Ok(code);
                }
                other => eprintln!("Unknown command `/{other}`. Type /help."),
            }
            continue;
        }
        match try_launch(
            &engine,
            &mut store,
            &mut session_id,
            &opts,
            text,
            "text",
            false,
        ) {
            Ok(None) => {}
            Ok(Some(result)) => {
                println_task_result(&result);
                last_code = if result.success { 0 } else { 1 };
                continue;
            }
            Err(err) => {
                eprintln!("Could not open: {err:#}");
                last_code = 1;
                continue;
            }
        }
        match ensure_provider_consent(&mut cfg, &engine, &opts) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(err) => {
                eprintln!("Consent error: {err:#}");
                continue;
            }
        }
        match execute_task(
            &engine,
            &mut store,
            &mut session_id,
            &opts,
            text,
            "text",
            true,
        ) {
            Ok(result) => last_code = if result.success { 0 } else { 1 },
            Err(err) => eprintln!("Task failed: {err:#}"),
        }
    }
    engine.shutdown();
    Ok(last_code)
}

fn save_and_apply(cfg: &mut Config, engine: &Engine) -> Result<()> {
    cfg.save()?;
    engine.update_config(cfg.clone());
    Ok(())
}

fn ensure_provider_consent(cfg: &mut Config, engine: &Engine, opts: &TaskOptions) -> Result<bool> {
    let Some((key, label, detail)) = engine.consent_required(opts) else {
        return Ok(true);
    };
    println!(
        "Privacy notice: the desktop runtime will share screen images and task text with {label} ({detail}). Voice commands use the configured speech server."
    );
    if !std::io::stdin().is_terminal() {
        eprintln!(
            "Provider consent required for {label}; run interactively to accept or set consented_providers in config."
        );
        return Ok(false);
    }
    print!("Do you agree to share screen images and task text with {label}? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        if !cfg.consented_providers.iter().any(|p| p == &key) {
            cfg.consented_providers.push(key);
        }
        save_and_apply(cfg, engine)?;
        Ok(true)
    } else {
        println!("Not sent: provider consent declined.");
        Ok(false)
    }
}

fn voice_once(
    cfg: &mut Config,
    engine: &Engine,
    store: &mut SessionStore,
    session_id: &mut Option<String>,
    opts: &mut TaskOptions,
    transcribe_only: bool,
) -> Result<Option<TaskResult>> {
    if engine.whisper_status().is_none() {
        println!("Starting local Whisper (first use can take a few seconds)...");
    }
    engine.ensure_whisper()?;
    let mut recording = engine.start_recording()?;
    println!("Recording. Press Enter to stop.");
    let _ = read_line("")?;
    let path_owned = recording.path().to_path_buf();
    let _guard = FileRemovalGuard::new(path_owned);
    let path = recording.stop()?;
    println!("Transcribing on this device...");
    let transcript = engine.transcribe_file(&path)?;
    if transcript.trim().is_empty() {
        println!("No speech detected.");
        return Ok(None);
    }
    println!("Heard: {transcript}");
    if transcribe_only {
        return Ok(None);
    }
    if let Some(result) = try_launch(engine, store, session_id, opts, &transcript, "voice", false)?
    {
        println_task_result(&result);
        return Ok(Some(result));
    }
    if !ensure_provider_consent(cfg, engine, opts)? {
        return Ok(None);
    }
    execute_task(engine, store, session_id, opts, &transcript, "voice", true).map(Some)
}

/// Open websites and apps when the request asks only for that. `None`: the
/// request is for the desktop runtime. Questions go to stderr so `--json` stays clean.
fn try_launch(
    engine: &Engine,
    store: &mut SessionStore,
    session_id: &mut Option<String>,
    opts: &TaskOptions,
    prompt: &str,
    source: &str,
    yes: bool,
) -> Result<Option<TaskResult>> {
    if opts.fake {
        return Ok(None);
    }
    let Some(plan) = crate::launcher::plan(prompt) else {
        return Ok(None);
    };
    let place = plan.place();
    eprintln!(
        "This opens on your computer{}{place}:",
        if place.is_empty() { "" } else { ", " }
    );
    for target in &plan.targets {
        eprintln!("  {} · {}", target.label(), target.detail());
    }
    let declined = |why: &str| TaskResult {
        cancelled: true,
        error: Some(why.into()),
        ..Default::default()
    };
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Ok(Some(declined(
                "Nothing was opened: this needs your confirmation. Add --yes to open without asking.",
            )));
        }
        eprint!("Open? [y/N] ");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if !matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(Some(declined("Nothing was opened.")));
        }
    }
    let turn = Turn::new(
        prompt,
        source,
        "",
        "opened without AI",
        crate::engine::DIRECT_MODE,
        None,
        false,
    );
    let (sid, tid) = store.start_turn(session_id.as_deref(), turn)?;
    *session_id = Some(sid.clone());
    let result = engine.run_launch(&plan);
    finish_turn(store, &sid, &tid, &result)?;
    Ok(Some(result))
}

/// Drive mode asks before every request; only the whole word counts.
fn ask_control() -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprintln!(
        "Drive mode: for this one request, the desktop runtime will move your real mouse and type on your real keyboard, in any window, and press Enter by itself, for example to search. It can make up to 30 model requests in 10 minutes. Close anything private first."
    );
    eprint!("Press Ctrl+C here to stop it. Type yes to allow: ");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().eq_ignore_ascii_case("yes"))
}

fn finish_turn(store: &mut SessionStore, sid: &str, tid: &str, result: &TaskResult) -> Result<()> {
    store.update_turn(sid, tid, |turn| {
        for line in &result.lines {
            turn.push_line(line);
        }
        turn.status = if result.success {
            "completed".into()
        } else if result.cancelled {
            "cancelled".into()
        } else {
            "failed".into()
        };
        turn.summary = result.summary.clone();
        turn.error = result.error.clone();
        turn.ended_at = Some(chrono::Utc::now());
        turn.duration_ms = result.duration_ms;
    });
    store.save()
}

fn execute_task(
    engine: &Engine,
    store: &mut SessionStore,
    session_id: &mut Option<String>,
    opts: &TaskOptions,
    prompt: &str,
    source: &str,
    echo: bool,
) -> Result<TaskResult> {
    let preset = find_model_preset(&opts.model_id)
        .ok_or_else(|| anyhow::anyhow!("unknown model `{}`", opts.model_id))?;
    let mut opts = opts.clone();
    if opts.mode == crate::config::DRIVE_MODE && !opts.allow_control {
        opts.allow_control = ask_control()?;
        if !opts.allow_control {
            return Ok(TaskResult {
                cancelled: true,
                error: Some("Nothing was done: Drive mode needs you to type yes.".into()),
                ..Default::default()
            });
        }
    }
    let opts = &opts;
    let turn = Turn::new(
        prompt,
        source,
        preset.id,
        &engine.config().model_label(),
        &opts.mode,
        opts.private_app.as_deref(),
        opts.fake,
    );
    let (sid, tid) = store.start_turn(session_id.as_deref(), turn)?;
    *session_id = Some(sid.clone());
    if echo {
        println!();
    }
    let result = engine.run_task(opts, prompt, |event| match event {
        TaskEvent::Stage(stage) => {
            if echo {
                println!("  · {stage}");
            }
        }
        TaskEvent::Line(line) => {
            if echo {
                println!("  {line}");
            }
        }
    });
    finish_turn(store, &sid, &tid, &result)?;
    let simulated = store
        .find(&sid)
        .and_then(|s| s.turns.iter().find(|t| t.id == tid))
        .is_some_and(Turn::is_simulated);
    if echo && simulated {
        println!("  {}", crate::engine::SIMULATED_LABEL);
    }
    Ok(result)
}

fn println_task_result(result: &TaskResult) {
    if result.success {
        if let Some(summary) = &result.summary {
            println!("✓ {summary}");
        } else {
            println!("✓ Completed in {}ms", result.duration_ms);
        }
    } else if let Some(err) = &result.error {
        println!("✗ {err}");
    } else {
        println!("✗ Task failed");
    }
}

fn print_banner(cfg: &Config, store: &SessionStore, active: Option<&str>) {
    let preset = cfg.selected_model();
    println!("Ann Voice Agent — talk, it clicks.");
    println!(
        "Model: {} ({}) · Mode: {}{}{}",
        cfg.model_label(),
        preset.id,
        cfg.mode,
        cfg.private_app
            .as_deref()
            .map(|a| format!(" · target {a}"))
            .unwrap_or_default(),
        if cfg.fake { " · fake demo" } else { "" }
    );
    println!(
        "Sessions: {} · Config: {}",
        store.path().display(),
        cfg.config_file_path().display()
    );
    if let Some(id) = active {
        if let Some(s) = store.find(id) {
            println!("Active session: {} — {}", s.id, s.title);
        }
    }
    println!("Press Enter to speak, type a request, or /help for commands.");
    println!();
}

fn print_status(cfg: &Config, engine: &Engine, opts: &TaskOptions, session: Option<&str>) {
    println!("Model:    {} ({})", cfg.model_label(), opts.model_id);
    println!(
        "Mode:     {}{}",
        opts.mode,
        if opts.fake { " · fake demo" } else { "" }
    );
    println!(
        "Target:   {}",
        opts.private_app.as_deref().unwrap_or("(none)")
    );
    println!(
        "Bridge:   {}",
        engine
            .bridge_status()
            .map(|b| b.base_url)
            .unwrap_or_else(|| "(not started yet)".into())
    );
    println!(
        "Brain:    {}",
        engine
            .brain_port()
            .map(|p| format!("127.0.0.1:{p}"))
            .unwrap_or_else(|| "(not started yet)".into())
    );
    println!(
        "Whisper:  {}",
        match engine.whisper_status() {
            Some(true) => "external server",
            Some(false) => "local server ready",
            None => "starts on first voice command",
        }
    );
    println!("Session:  {}", session.unwrap_or("(new)"));
    println!("Config:   {}", cfg.config_file_path().display());
    if let Some(err) = engine.bridge_error() {
        println!("Bridge error: {err}");
    }
    if let Some(err) = engine.whisper_error() {
        println!("Whisper error: {err}");
    }
}

fn print_help() {
    println!(
        "Voice & tasks:
  <empty line>                 start/stop push-to-talk and run the transcript
  <text>                       run a typed request through the desktop runtime
  open gmail and github        open websites or installed apps, after you confirm
  !<shell command>             run a local shell command
  /check-audio <wav>           transcribe a WAV without sharing the screen

Models, mode & session:
  /models                      list selectable model presets
  /model [name]                show or switch model
  /mode [dry-run|guide|background|drive]  show or switch desktop mode
  /target [app|off]            target app for background mode
  /fake [on|off]               toggle simulated screen/backends
  /status                      current model, bridge, brain and voice status
  /sessions, /session <id>     list or resume sessions
  /new                         start a new session
  /history, /export [file]     show or export the active session

Setup & diagnostics:
  /doctor                      check paths, model provider, gateway, voice, model
  /config [show|set k v]       inspect or update configuration
  /install, /ui, /voice        install launcher, open desktop UI, standalone voice
  /help, /quit                 this help or exit"
    );
}

fn read_line(prompt: &str) -> Result<Option<String>> {
    print!("{prompt}");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    let n = std::io::stdin()
        .read_line(&mut line)
        .context("reading stdin")?;
    if n == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim_end_matches(['\r', '\n']).to_string()))
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// Keep unused import warnings away when resolving aliases in help/docs.
#[allow(dead_code)]
fn _alias_check(name: &str) -> Result<&'static crate::model_presets::ModelPreset> {
    resolve_model_preset(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_accepts_run_and_global_overrides() {
        let cli = Cli::try_parse_from([
            "flashfreefall",
            "--model",
            "deepseek-flash",
            "--mode",
            "guide",
            "--fake",
            "run",
            "open",
            "browser",
        ])
        .unwrap();
        assert_eq!(cli.model.as_deref(), Some("deepseek-flash"));
        assert!(cli.fake);
        match cli.command.unwrap() {
            Commands::Run { message, .. } => assert_eq!(message, vec!["open", "browser"]),
            _ => panic!("expected run"),
        }
    }

    #[test]
    fn clap_accepts_ui_entry() {
        let cli =
            UiCli::try_parse_from(["freefall-ui", "--model", "flash-fast", "--fake"]).unwrap();
        assert!(cli.fake);
        assert_eq!(cli.model.as_deref(), Some("flash-fast"));
    }
}
