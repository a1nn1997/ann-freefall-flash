//! Ann Voice Agent desktop UI (egui/eframe).
//!
//! A native voice-first workspace sharing one persistent config, engine,
//! model catalog, session store and diagnostics between CLI and UI. The Voice
//! page is a push-to-talk surface: speak, transcribe locally, then let the
//! configured desktop runtime act in the chosen safety mode.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Layout,
    Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui,
};
use egui::epaint::Shape;

use crate::config::{Config, DRIVE_MODE};
use crate::diagnostics::{Check, CheckStatus};
use crate::engine::{wants_action, Engine, TaskEvent, TaskOptions, TaskResult, DRIVE_MAX_STEPS};
use crate::history::{SessionRecord, SessionStore, Turn};
use crate::launcher::{self, LaunchPlan};
use crate::model_presets::{find_model_preset, ModelPreset, MODEL_PRESETS};
use crate::voice::{FileRemovalGuard, Recording};

const ORANGE: Color32 = Color32::from_rgb(0xff, 0x7a, 0x45);

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/ann-voice-agent.png");

fn load_icon_data() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (width, height) = (img.width(), img.height());
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("ann-voice-agent-logo", color, egui::TextureOptions::LINEAR))
}

pub fn run(config: Config) -> Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1220.0, 820.0])
        .with_min_inner_size([940.0, 640.0])
        .with_title("Ann Voice Agent");
    if let Some(icon) = load_icon_data() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        // On Wayland, waiting for the screen freezes the app while another
        // window covers it, so a finished task would not be recorded. The
        // desktop prevents tearing there anyway.
        vsync: std::env::var_os("WAYLAND_DISPLAY").is_none(),
        ..Default::default()
    };
    eframe::run_native(
        "Ann Voice Agent",
        options,
        Box::new(move |cc| {
            let app = UiApp::new(cc, config);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow!("eframe failed: {e}"))
}

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Theme {
    dark: bool,
    bg: Color32,
    sidebar: Color32,
    border: Color32,
    text: Color32,
    text2: Color32,
    text3: Color32,
    row_hover: Color32,
    row_selected: Color32,
    card: Color32,
    card_soft: Color32,
    bubble: Color32,
    accent: Color32,
    accent_soft: Color32,
    accent_text: Color32,
    btn_primary_bg: Color32,
    btn_primary_fg: Color32,
    ok: Color32,
    warn: Color32,
    danger: Color32,
    code_bg: Color32,
}

impl Theme {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                bg: Color32::from_rgb(0x12, 0x13, 0x16),
                sidebar: Color32::from_rgb(0x18, 0x19, 0x1d),
                border: Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                text: Color32::from_rgb(0xf9, 0xfa, 0xfb),
                text2: Color32::from_rgb(0xcf, 0xd3, 0xd6),
                text3: Color32::from_rgb(0x98, 0x9c, 0xa1),
                row_hover: Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                row_selected: Color32::from_rgb(0x2d, 0x2e, 0x33),
                card: Color32::from_rgb(0x1a, 0x1b, 0x1f),
                card_soft: Color32::from_rgb(0x23, 0x24, 0x29),
                bubble: Color32::from_rgb(0x2d, 0x2e, 0x33),
                accent: Color32::from_rgb(0xff, 0x6b, 0x3d),
                accent_soft: Color32::from_rgb(0x3b, 0x25, 0x1f),
                accent_text: Color32::from_rgb(0xff, 0xb0, 0x8a),
                btn_primary_bg: Color32::from_rgb(0xf9, 0xfa, 0xfb),
                btn_primary_fg: Color32::from_rgb(0x0f, 0x11, 0x15),
                ok: Color32::from_rgb(0x4c, 0xc3, 0x8a),
                warn: Color32::from_rgb(0xe6, 0xa2, 0x3c),
                danger: Color32::from_rgb(0xf0, 0x71, 0x71),
                code_bg: Color32::from_rgb(0x0e, 0x0f, 0x12),
            }
        } else {
            Self {
                dark: false,
                bg: Color32::from_rgb(0xff, 0xff, 0xff),
                sidebar: Color32::from_rgb(0xf8, 0xf9, 0xfb),
                border: Color32::from_rgba_unmultiplied(0, 0, 0, 22),
                text: Color32::from_rgb(0x0f, 0x11, 0x15),
                text2: Color32::from_rgb(0x53, 0x58, 0x5f),
                text3: Color32::from_rgb(0x8b, 0x8f, 0x96),
                row_hover: Color32::from_rgba_unmultiplied(0, 0, 0, 12),
                row_selected: Color32::from_rgb(0xe8, 0xea, 0xee),
                card: Color32::from_rgb(0xfa, 0xfa, 0xfb),
                card_soft: Color32::from_rgb(0xf1, 0xf2, 0xf4),
                bubble: Color32::from_rgb(0xec, 0xee, 0xf2),
                accent: Color32::from_rgb(0xe8, 0x59, 0x2c),
                accent_soft: Color32::from_rgb(0xff, 0xe9, 0xdf),
                accent_text: Color32::from_rgb(0xc2, 0x40, 0x18),
                btn_primary_bg: Color32::from_rgb(0x18, 0x1a, 0x1f),
                btn_primary_fg: Color32::from_rgb(0xff, 0xff, 0xff),
                ok: Color32::from_rgb(0x1f, 0x9d, 0x62),
                warn: Color32::from_rgb(0xc2, 0x7d, 0x12),
                danger: Color32::from_rgb(0xd6, 0x45, 0x45),
                code_bg: Color32::from_rgb(0xf3, 0xf4, 0xf6),
            }
        }
    }

    fn apply(&self, ctx: &egui::Context) {
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = self.bg;
        visuals.window_fill = self.card;
        visuals.extreme_bg_color = self.code_bg;
        visuals.faint_bg_color = self.card_soft;
        visuals.override_text_color = Some(self.text);
        visuals.widgets.noninteractive.bg_fill = self.card;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.bg_fill = self.card_soft;
        visuals.widgets.inactive.weak_bg_fill = self.card_soft;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.text2);
        visuals.widgets.hovered.bg_fill = self.row_hover;
        visuals.widgets.hovered.weak_bg_fill = self.row_hover;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.text);
        visuals.widgets.active.bg_fill = self.row_selected;
        visuals.widgets.active.weak_bg_fill = self.row_selected;
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.text);
        visuals.selection.bg_fill = self.accent_soft;
        visuals.selection.stroke = Stroke::new(1.0, self.accent_text);
        visuals.window_corner_radius = CornerRadius::same(14);
        ctx.set_visuals(visuals);
        ctx.style_mut(|style| {
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.button_padding = vec2(10.0, 6.0);
            style.spacing.interact_size.y = 30.0;
            style.visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
            style.visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
            style.visuals.widgets.active.corner_radius = CornerRadius::same(8);
        });
    }
}

fn paint_logo(painter: &egui::Painter, rect: Rect) {
    let r = rect.height() * 0.24;
    painter.rect_filled(
        rect,
        CornerRadius::same(r as u8),
        Color32::from_rgb(0x1b, 0x1c, 0x20),
    );
    let c = rect.center();
    let radius = rect.width() * 0.34;
    painter.circle_filled(
        c,
        radius + 3.0,
        Color32::from_rgba_unmultiplied(255, 122, 69, 40),
    );
    painter.circle_filled(c, radius, ORANGE);
    let w = rect.width();
    let h = rect.height();
    let left = rect.left();
    let top = rect.top();
    let p = |fx: f32, fy: f32| pos2(left + w * fx, top + h * fy);
    let white = Color32::WHITE;
    // Two triangles form the lightning bolt.
    painter.add(Shape::convex_polygon(
        vec![p(0.56, 0.18), p(0.30, 0.53), p(0.52, 0.53)],
        white,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![p(0.50, 0.45), p(0.42, 0.84), p(0.72, 0.43)],
        white,
        Stroke::NONE,
    ));
}

fn pill(ui: &mut Ui, t: &Theme, text: &str, dot: Option<Color32>) {
    Frame::new()
        .fill(t.card_soft)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(color) = dot {
                    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, color);
                }
                ui.label(
                    RichText::new(text)
                        .font(FontId::proportional(12.0))
                        .color(t.text2),
                );
            });
        });
}

fn styled_button(ui: &mut Ui, label: &str, bg: Color32, fg: Color32) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(FontId::proportional(13.5))
                .color(fg),
        )
        .fill(bg)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(9))
        .min_size(vec2(0.0, 32.0)),
    )
    .clicked()
}

fn secondary_button(ui: &mut Ui, t: &Theme, label: &str) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .font(FontId::proportional(13.5))
                .color(t.text),
        )
        .fill(t.card_soft)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(9))
        .min_size(vec2(0.0, 32.0)),
    )
    .clicked()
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

fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

// ---------------------------------------------------------------------------
// Application state and events
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Voice,
    History,
    Models,
    Diagnostics,
    Settings,
}

enum VoicePhase {
    Idle,
    Recording {
        started: Instant,
        recording: Option<Recording>,
    },
    Transcribing,
    Error(String),
}

struct RunningUi {
    session_id: String,
    _turn_id: String,
    _started: Instant,
    /// Freefall is using the real mouse and keyboard.
    drive: bool,
}

/// A Drive request, waiting for the user's yes to this one run.
#[derive(Clone)]
struct PendingControl {
    prompt: String,
    source: String,
    /// Asked because the request wants something done while the mode is Dry
    /// run, so only planning it is offered too.
    can_plan: bool,
}

/// A desktop notification with the outcome of a Drive run, where the desktop
/// has `notify-send`.
fn notify_done(result: &TaskResult) {
    let (title, text) = match (&result.error, &result.summary) {
        _ if result.cancelled => (
            "Desktop runtime stopped",
            "You have your mouse and keyboard back.",
        ),
        (Some(err), _) => ("Desktop runtime could not finish", err.as_str()),
        (None, Some(text)) => ("Desktop runtime finished", text.as_str()),
        (None, None) => ("Desktop runtime finished", ""),
    };
    // Notification servers read simple markup.
    let text = truncate(text, 240)
        .replace('&', "&amp;")
        .replace('<', "&lt;");
    let mut cmd = std::process::Command::new("notify-send");
    cmd.args(["--app-name=Ann Voice Agent", "--icon=ann-voice-agent", "--"])
        .args([title, &text])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.status();
}

/// The app's window before it shrank for a Drive run.
#[derive(Clone, Copy)]
struct FullWindow {
    size: egui::Vec2,
    maximized: bool,
    fullscreen: bool,
}

/// Freefall's small window while it drives.
const DRIVE_PANEL: egui::Vec2 = vec2(420.0, 96.0);

/// How a request may start: `Ask` first when it needs the user's yes.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    Ask,
    /// The user chose to see only the plan.
    Plan,
    /// The user allowed the real mouse and keyboard for this request.
    Control,
}

/// A request to open websites or apps, waiting for the user's yes.
#[derive(Clone)]
struct PendingLaunch {
    prompt: String,
    source: String,
    plan: LaunchPlan,
    /// The pass it was asked in, so the Enter that sent the request does not
    /// also confirm it.
    asked_in: u64,
}

/// Modes with what each one really does.
const MODES: [(&str, &str, &str); 4] = [
    ("dry-run", "Dry run", "plans the steps, changes nothing"),
    ("guide", "Guide", "explains the steps, changes nothing"),
    (
        "background",
        "Background",
        "presses and fills labelled controls in one open app",
    ),
    (
        DRIVE_MODE,
        "Drive",
        "uses your real mouse and keyboard, asks each time",
    ),
];

const SIMULATED_HINT: &str = "The desktop runtime only planned these steps. To let it use your mouse and keyboard, choose Drive. To open websites or apps, ask only for that, for example “open gmail”.";

#[derive(Clone)]
struct PendingConsent {
    prompt: String,
    source: String,
    provider_key: String,
    provider_label: String,
    provider_detail: String,
}

/// Take the keyboard away from the message box.
fn release_focus(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// True only for the first press of Space; keyboard auto-repeat is ignored.
fn space_pressed_once(ctx: &egui::Context) -> bool {
    key_pressed_once(ctx, egui::Key::Space)
}

fn key_pressed_once(ctx: &egui::Context, wanted: egui::Key) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } if *key == wanted
            )
        })
    })
}

enum UiEvent {
    WhisperReady(std::result::Result<(), String>),
    Transcript(std::result::Result<String, String>),
    TaskStage {
        session_id: String,
        turn_id: String,
        stage: String,
    },
    TaskLine {
        session_id: String,
        turn_id: String,
        line: String,
    },
    TaskDone {
        session_id: String,
        turn_id: String,
        result: TaskResult,
    },
    DoctorReady(Vec<Check>),
}

#[derive(Clone, Default)]
struct SettingsDraft {
    fake: bool,
    timeout: String,
    brain_port: String,
    bridge_port: String,
    whisper_language: String,
    theme: String,
    runtime_backend: String,
    runtime_command: String,
    runtime_args: String,
    apprun: String,
    provider_label: String,
    provider_base_url: String,
    provider_model: String,
    provider_api_key: String,
    whisper_binary: String,
    whisper_model: String,
    recorder: String,
}

impl SettingsDraft {
    fn from_config(cfg: &Config) -> Self {
        Self {
            fake: cfg.fake,
            timeout: cfg.task_timeout_secs.to_string(),
            brain_port: cfg.brain_port.to_string(),
            bridge_port: cfg.bridge_port.to_string(),
            whisper_language: cfg.whisper.language.clone(),
            theme: cfg.ui.theme.clone(),
            runtime_backend: cfg.runtime.backend.as_str().to_string(),
            runtime_command: cfg
                .runtime
                .command
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            runtime_args: cfg.runtime.args.join(" "),
            apprun: cfg
                .runtime
                .apprun
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            provider_label: cfg.provider.label.clone(),
            provider_base_url: cfg.provider.base_url.clone(),
            provider_model: cfg.provider.model.clone(),
            provider_api_key: cfg.provider.api_key.clone().unwrap_or_default(),
            whisper_binary: cfg.whisper.binary.display().to_string(),
            whisper_model: cfg.whisper.model.display().to_string(),
            recorder: cfg.recorder.display().to_string(),
        }
    }
}

struct UiApp {
    config: Config,
    engine: Arc<Engine>,
    store: SessionStore,
    active_session: Option<String>,
    page: Page,
    theme: Theme,
    applied_theme_key: String,
    logo: Option<egui::TextureHandle>,
    // selectors
    model_id: String,
    mode: String,
    private_app: String,
    fake: bool,
    // composer/voice state
    input: String,
    voice_phase: VoicePhase,
    whisper_ready: bool,
    whisper_error: Option<String>,
    running: Option<RunningUi>,
    transcript_preview: Option<String>,
    last_error: Option<String>,
    // background channels
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    // diagnostics / settings
    checks: Vec<Check>,
    doctor_loading: bool,
    doctor_loaded: bool,
    draft: SettingsDraft,
    pending_consent: Option<PendingConsent>,
    pending_launch: Option<PendingLaunch>,
    pending_control: Option<PendingControl>,
    /// The window to go back to after a Drive run.
    full_size: Option<FullWindow>,
    last_whisper_probe: Instant,
    // misc
    scroll_to_bottom: bool,
    toast: Option<(String, Instant, bool)>,
}

impl UiApp {
    fn new(cc: &eframe::CreationContext<'_>, config: Config) -> Self {
        Self::from_context(&cc.egui_ctx, config)
    }

    fn from_context(ctx: &egui::Context, config: Config) -> Self {
        let (tx, rx) = mpsc::channel();
        let engine = Arc::new(Engine::new(config.clone()));
        let store = SessionStore::open(&config).unwrap_or_else(|err| {
            let mut store = SessionStore::memory(&config);
            store.warning = Some(format!("Could not load session history. {err:#}"));
            store
        });
        let active_session = store.latest().map(|s| s.id.clone());
        let theme_key = config.ui.theme.clone();
        let theme = Theme::new(theme_is_dark(&theme_key));
        theme.apply(ctx);

        let draft = SettingsDraft::from_config(&config);
        let logo = load_logo_texture(ctx);
        let mut app = Self {
            model_id: config.selected_model_id().to_string(),
            mode: config.mode.clone(),
            private_app: config.private_app.clone().unwrap_or_default(),
            fake: config.fake,
            config,
            engine: engine.clone(),
            store,
            active_session,
            page: Page::Voice,
            theme,
            applied_theme_key: theme_key,
            logo,
            input: String::new(),
            voice_phase: VoicePhase::Idle,
            whisper_ready: false,
            whisper_error: None,
            running: None,
            transcript_preview: None,
            last_error: None,
            tx,
            rx,
            checks: Vec::new(),
            doctor_loading: false,
            doctor_loaded: false,
            draft,
            pending_consent: None,
            pending_launch: None,
            pending_control: None,
            full_size: None,
            last_whisper_probe: Instant::now() - Duration::from_secs(2),
            scroll_to_bottom: true,
            toast: None,
        };
        if let Some(warning) = app.store.warning.clone() {
            app.toast(warning.clone(), true);
            app.last_error = Some(warning);
        }
        if let Some(session) = app.active_session.clone() {
            app.active_session = Some(session);
        }
        if let Ok(preview) = std::env::var("FREEFALL_UI_PREVIEW") {
            for part in preview.split(',').map(|s| s.trim().to_ascii_lowercase()) {
                match part.as_str() {
                    "hero" | "new" => {
                        app.active_session = None;
                        app.page = Page::Voice;
                    }
                    "history" => app.page = Page::History,
                    "models" => app.page = Page::Models,
                    "diagnostics" | "doctor" => {
                        app.page = Page::Diagnostics;
                        app.refresh_doctor(ctx);
                    }
                    "settings" => {
                        app.page = Page::Settings;
                        app.draft = SettingsDraft::from_config(&app.config);
                    }
                    "light" => app.config.ui.theme = "light".into(),
                    "dark" => app.config.ui.theme = "dark".into(),
                    _ => {}
                }
            }
        }
        app.warm_whisper(ctx);
        app
    }

    fn warm_whisper(&self, ctx: &egui::Context) {
        let engine = self.engine.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = engine
                .ensure_whisper()
                .map(|_| ())
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(UiEvent::WhisperReady(result));
            ctx.request_repaint();
        });
    }

    fn refresh_doctor(&mut self, ctx: &egui::Context) {
        if self.doctor_loading {
            return;
        }
        self.doctor_loading = true;
        let engine = self.engine.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let checks = engine.doctor();
            let _ = tx.send(UiEvent::DoctorReady(checks));
            ctx.request_repaint();
        });
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some((text.into(), Instant::now(), error));
    }

    fn persist_selectors(&mut self) {
        self.config.model = self.model_id.clone();
        self.config.mode = self.mode.clone(); // Config::save never keeps Drive
        self.config.private_app = if self.private_app.trim().is_empty() {
            None
        } else {
            Some(self.private_app.trim().to_string())
        };
        self.config.fake = self.fake;
        self.engine.update_config(self.config.clone());
        if let Err(err) = self.config.save() {
            self.toast(format!("Could not save config: {err:#}"), true);
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                UiEvent::WhisperReady(result) => match result {
                    Ok(()) => {
                        self.whisper_ready = true;
                        self.whisper_error = None;
                    }
                    Err(err) => {
                        self.whisper_ready = false;
                        self.whisper_error = Some(err.clone());
                        self.toast(format!("Voice unavailable: {err}"), true);
                    }
                },
                UiEvent::Transcript(result) => match result {
                    Ok(text) if !text.trim().is_empty() => {
                        self.whisper_ready = true;
                        self.whisper_error = None;
                        self.transcript_preview = Some(text.clone());
                        self.voice_phase = VoicePhase::Idle;
                        self.run_task(text, "voice", ctx);
                    }
                    Ok(_) => {
                        self.whisper_ready = true;
                        self.whisper_error = None;
                        self.voice_phase = VoicePhase::Idle;
                        self.toast("No speech detected.", false);
                    }
                    Err(err) => {
                        self.engine.log("voice", &format!("request failed: {err}"));
                        self.voice_phase = VoicePhase::Idle;
                        if let Some(engine_err) = self.engine.whisper_error() {
                            self.whisper_ready = false;
                            self.whisper_error = Some(engine_err);
                        }
                        self.toast(format!("Voice: {err}"), true);
                    }
                },
                UiEvent::TaskStage {
                    session_id,
                    turn_id,
                    stage,
                } => {
                    self.store.update_turn(&session_id, &turn_id, |turn| {
                        turn.push_line(&format!("· {stage}"));
                    });
                    self.scroll_to_bottom = true;
                }
                UiEvent::TaskLine {
                    session_id,
                    turn_id,
                    line,
                } => {
                    self.store
                        .update_turn(&session_id, &turn_id, |turn| turn.push_line(&line));
                    self.scroll_to_bottom = true;
                }
                UiEvent::TaskDone {
                    session_id,
                    turn_id,
                    result,
                } => {
                    let status = if result.success {
                        "completed"
                    } else if result.cancelled {
                        "cancelled"
                    } else {
                        "failed"
                    };
                    self.store.update_turn(&session_id, &turn_id, |turn| {
                        turn.status = status.into();
                        turn.summary = result.summary.clone();
                        turn.error = result.error.clone();
                        turn.ended_at = Some(chrono::Utc::now());
                        turn.duration_ms = result.duration_ms;
                    });
                    if let Err(err) = self.store.save() {
                        self.engine.log("history", &format!("save failed: {err:#}"));
                        self.last_error = Some(format!("Could not save session: {err:#}"));
                    }
                    if let Some(err) = &result.error {
                        if !result.cancelled {
                            self.toast(err.clone(), true);
                        }
                    } else if let Some(summary) = &result.summary {
                        let label = self
                            .store
                            .find(&session_id)
                            .and_then(|s| s.turns.iter().find(|t| t.id == turn_id))
                            .map_or("Done", Turn::outcome_label);
                        let text = if label == "Done" {
                            format!("Done: {}", truncate(summary, 90))
                        } else {
                            label.to_string()
                        };
                        self.toast(text, false);
                    }
                    if result.cancelled {
                        self.toast("Task cancelled", false);
                    }
                    self.running = None;
                    self.scroll_to_bottom = true;
                }
                UiEvent::DoctorReady(checks) => {
                    self.checks = checks;
                    self.doctor_loading = false;
                    self.doctor_loaded = true;
                }
            }
        }
        if let Some((_, at, is_error)) = &self.toast {
            // Errors stay longer; they are also in logs/app.log.
            let shown = Duration::from_secs(if *is_error { 10 } else { 5 });
            if at.elapsed() > shown {
                self.toast = None;
            } else {
                ctx.request_repaint_after(shown - at.elapsed());
            }
        }
    }

    fn opts(&self) -> TaskOptions {
        TaskOptions {
            model_id: self.model_id.clone(),
            mode: self.mode.clone(),
            private_app: if self.private_app.trim().is_empty() {
                None
            } else {
                Some(self.private_app.trim().to_string())
            },
            fake: self.fake,
            allow_control: false,
        }
    }

    fn run_task(&mut self, prompt: String, source: &str, ctx: &egui::Context) {
        self.start_task(prompt, source, ctx, Start::Ask);
    }

    fn start_task(&mut self, prompt: String, source: &str, ctx: &egui::Context, start: Start) {
        let prompt = prompt.trim().to_string();
        if prompt.is_empty() || self.running.is_some() || self.question_open() {
            return;
        }
        if !self.fake {
            if let Some(plan) = launcher::plan(&prompt) {
                self.pending_launch = Some(PendingLaunch {
                    prompt,
                    source: source.to_string(),
                    plan,
                    asked_in: ctx.cumulative_pass_nr(),
                });
                release_focus(ctx);
                return;
            }
        }
        let Some(preset) = find_model_preset(&self.model_id) else {
            self.toast("Unknown model", true);
            return;
        };
        let mut opts = self.opts();
        if start == Start::Control {
            // For this request only: the mode picked in the window stays.
            opts.mode = DRIVE_MODE.into();
            opts.allow_control = true;
        }
        if opts.mode == "background" && opts.private_app.is_none() {
            self.toast(
                "Background mode needs a target app in Settings or the composer field.",
                true,
            );
            return;
        }
        if let Some((provider_key, provider_label, provider_detail)) =
            self.engine.consent_required(&opts)
        {
            if !self
                .config
                .consented_providers
                .iter()
                .any(|p| p == &provider_key)
            {
                self.pending_consent = Some(PendingConsent {
                    prompt,
                    source: source.to_string(),
                    provider_key,
                    provider_label,
                    provider_detail,
                });
                release_focus(ctx);
                return;
            }
        }
        // A dry run of a real task spends model requests on pretending, so ask.
        let can_plan = opts.mode == "dry-run" && !opts.fake && wants_action(&prompt);
        if start == Start::Ask && (opts.mode == DRIVE_MODE || can_plan) {
            self.pending_control = Some(PendingControl {
                prompt,
                source: source.to_string(),
                can_plan,
            });
            release_focus(ctx);
            return;
        }
        let drive = opts.mode == DRIVE_MODE;
        let turn = Turn::new(
            &prompt,
            source,
            preset.id,
            &self.config.model_label(),
            &opts.mode,
            opts.private_app.as_deref(),
            opts.fake,
        );
        let (session_id, turn_id) =
            match self.store.start_turn(self.active_session.as_deref(), turn) {
                Ok(ids) => ids,
                Err(err) => {
                    self.toast(format!("Could not start session: {err:#}"), true);
                    return;
                }
            };
        self.active_session = Some(session_id.clone());
        self.running = Some(RunningUi {
            session_id: session_id.clone(),
            _turn_id: turn_id.clone(),
            _started: Instant::now(),
            drive,
        });
        self.scroll_to_bottom = true;
        self.input.clear();
        self.transcript_preview = None;

        let engine = self.engine.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut last_stage = String::new();
            let result = engine.run_task(&opts, &prompt, |event| match event {
                TaskEvent::Stage(stage) => {
                    last_stage = stage.clone();
                    let _ = tx.send(UiEvent::TaskStage {
                        session_id: session_id.clone(),
                        turn_id: turn_id.clone(),
                        stage,
                    });
                    ctx.request_repaint();
                }
                TaskEvent::Line(line) => {
                    let _ = tx.send(UiEvent::TaskLine {
                        session_id: session_id.clone(),
                        turn_id: turn_id.clone(),
                        line,
                    });
                    ctx.request_repaint();
                }
            });
            let _ = last_stage;
            if drive {
                // The window may be behind the one Freefall worked in.
                notify_done(&result);
            }
            let _ = tx.send(UiEvent::TaskDone {
                session_id,
                turn_id,
                result,
            });
            ctx.request_repaint();
        });
    }

    /// Open the confirmed websites and apps, and keep it in the history.
    fn run_launch(&mut self, pending: PendingLaunch, ctx: &egui::Context) {
        if self.running.is_some() {
            return;
        }
        let turn = Turn::new(
            &pending.prompt,
            &pending.source,
            "",
            "opened without AI",
            crate::engine::DIRECT_MODE,
            None,
            false,
        );
        let (session_id, turn_id) =
            match self.store.start_turn(self.active_session.as_deref(), turn) {
                Ok(ids) => ids,
                Err(err) => {
                    self.toast(format!("Could not start session: {err:#}"), true);
                    return;
                }
            };
        self.active_session = Some(session_id.clone());
        self.running = Some(RunningUi {
            session_id: session_id.clone(),
            _turn_id: turn_id.clone(),
            _started: Instant::now(),
            drive: false,
        });
        self.scroll_to_bottom = true;
        self.transcript_preview = None;
        let engine = self.engine.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = engine.run_launch(&pending.plan);
            for line in &result.lines {
                let _ = tx.send(UiEvent::TaskLine {
                    session_id: session_id.clone(),
                    turn_id: turn_id.clone(),
                    line: line.clone(),
                });
            }
            let _ = tx.send(UiEvent::TaskDone {
                session_id,
                turn_id,
                result,
            });
            ctx.request_repaint();
        });
    }

    /// A question is on screen: no recording until it is answered.
    fn question_open(&self) -> bool {
        self.pending_consent.is_some()
            || self.pending_launch.is_some()
            || self.pending_control.is_some()
    }

    /// Give a declined typed request back to the message box.
    fn give_back(&mut self, prompt: String, source: &str) {
        if source == "text" && self.input.trim().is_empty() {
            self.input = prompt;
        }
    }

    fn toggle_mic(&mut self, ctx: &egui::Context) {
        if self.question_open() && !matches!(self.voice_phase, VoicePhase::Recording { .. }) {
            return;
        }
        match &mut self.voice_phase {
            VoicePhase::Idle | VoicePhase::Error(_) => {
                if self.running.is_some() {
                    self.toast("A task is already running. Cancel it first.", false);
                    return;
                }
                // Retry starting Whisper after a previous error or a dead server.
                if self.whisper_error.is_some() || !self.engine.whisper_live_ready() {
                    self.whisper_error = None;
                    self.whisper_ready = false;
                    self.warm_whisper(ctx);
                }
                match self.engine.start_recording() {
                    Ok(rec) => {
                        self.voice_phase = VoicePhase::Recording {
                            started: Instant::now(),
                            recording: Some(rec),
                        };
                        self.transcript_preview = None;
                    }
                    Err(err) => {
                        self.engine
                            .log("voice", &format!("recorder start failed: {err:#}"));
                        self.voice_phase = VoicePhase::Error(format!("{err:#}"));
                        self.toast(format!("Microphone: {err:#}"), true);
                    }
                }
            }
            VoicePhase::Recording { started, recording } => {
                let elapsed = started.elapsed();
                let Some(mut rec) = recording.take() else {
                    return;
                };
                if elapsed < Duration::from_millis(300) {
                    let path = rec.path().to_path_buf();
                    drop(rec);
                    let _ = std::fs::remove_file(path);
                    self.voice_phase = VoicePhase::Idle;
                    self.toast("Recording too short — try again.", false);
                    return;
                }
                self.voice_phase = VoicePhase::Transcribing;
                let engine = self.engine.clone();
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = (|| -> std::result::Result<String, String> {
                        let path_owned = rec.path().to_path_buf();
                        let _guard = FileRemovalGuard::new(path_owned);
                        let path = rec.stop().map_err(|e| format!("{e:#}"))?;
                        let text = engine
                            .transcribe_file(&path)
                            .map_err(|e| format!("{e:#}"))?;
                        Ok(text)
                    })();
                    let _ = tx.send(UiEvent::Transcript(result));
                    ctx.request_repaint();
                });
            }
            VoicePhase::Transcribing => {}
        }
    }

    fn open_session(&mut self, id: String) {
        self.active_session = Some(id);
        self.page = Page::Voice;
        self.scroll_to_bottom = true;
    }

    fn new_session(&mut self, ctx: &egui::Context) {
        if self.running.is_some() {
            self.toast("Wait for the running task or cancel it first.", false);
            return;
        }
        self.active_session = None;
        self.page = Page::Voice;
        self.input.clear();
        self.transcript_preview = None;
        self.voice_phase = VoicePhase::Idle;
        self.last_error = None;
        ctx.request_repaint();
    }

    fn active_turns(&self) -> (Option<SessionRecord>, Vec<Turn>) {
        let Some(id) = &self.active_session else {
            return (None, Vec::new());
        };
        match self.store.find(id) {
            Some(session) => (Some(session.clone()), session.turns.clone()),
            None => (None, Vec::new()),
        }
    }

    // -----------------------------------------------------------------------
    // update + top/side layout
    // -----------------------------------------------------------------------

    fn update_page(&mut self, ctx: &egui::Context) {
        let dark = theme_is_dark(&self.config.ui.theme);
        let key = format!("{dark}");
        if key != self.applied_theme_key {
            self.theme = Theme::new(dark);
            self.theme.apply(ctx);
            self.applied_theme_key = key;
        }

        if self.drive_window(ctx) {
            return;
        }

        let t = self.theme;

        egui::TopBottomPanel::top("topbar")
            .exact_height(56.0)
            .frame(
                Frame::new()
                    .fill(t.sidebar)
                    .stroke(Stroke::new(1.0, t.border))
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| self.top_bar(ui, &t));

        egui::SidePanel::left("sidebar")
            .exact_width(258.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(t.sidebar)
                    .inner_margin(Margin::symmetric(12, 12)),
            )
            .show(ctx, |ui| self.sidebar(ui, &t));

        if let Some((text, _, is_error)) = &self.toast {
            egui::TopBottomPanel::top("status-feedback").show(ctx, |ui| {
                ui.set_max_height(64.0);
                ScrollArea::vertical().max_height(64.0).show(ui, |ui| {
                    ui.colored_label(if *is_error { t.danger } else { t.ok }, text);
                });
            });
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(t.bg).inner_margin(Margin::same(0)))
            .show(ctx, |ui| match self.page {
                Page::Voice => self.voice_page(ui, ctx, &t),
                Page::History => self.history_page(ui, &t),
                Page::Models => self.models_page(ui, &t),
                Page::Diagnostics => self.diagnostics_page(ui, ctx, &t),
                Page::Settings => self.settings_page(ui, ctx, &t),
            });

        ctx.request_repaint_after(Duration::from_secs(1));
        if matches!(self.voice_phase, VoicePhase::Recording { .. }) {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        self.consent_modal(ctx, &t);
        self.launch_modal(ctx, &t);
        self.control_modal(ctx, &t);
    }

    fn control_modal(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some(pending) = self.pending_control.clone() else {
            return;
        };
        let mut decision: Option<Option<Start>> = None;
        // Buttons only: a stray Enter must not hand over the mouse.
        egui::Modal::new(Id::new("allow-control")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading(if pending.can_plan {
                "Do this for real?"
            } else {
                "Let the desktop runtime use your mouse and keyboard?"
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Your request: “{}”", truncate(&pending.prompt, 160)))
                    .font(FontId::proportional(13.5))
                    .color(t.text),
            );
            ui.add_space(6.0);
            let desktop_asks = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                "Your desktop asks next. Under “Remote Desktop”, switch on “Allow Remote Interaction”, then press Share. If it offers a stop shortcut, press Add."
            } else {
                ""
            };
            let limits = format!(
                "It takes up to 10 minutes and {DRIVE_MAX_STEPS} steps. Each step sends a picture of your screen to {} and is one model request.",
                self.config.model_label()
            );
            for line in [
                "The desktop runtime will use your real mouse and keyboard. It can click and type in any window until this request ends. Close anything private first.",
                &limits,
                "To stop, press Esc twice on X11 or Ctrl+Super+Esc on Wayland, or press Stop in the small window (another window may cover it).",
                "It presses Enter and Space on its own, for example to search. For steps that look like sending, deleting, buying or signing in, a notification asks you first, but its check can miss one, so watch it.",
                desktop_asks,
            ]
            .into_iter()
            .filter(|line| !line.is_empty())
            {
                ui.label(
                    RichText::new(line)
                        .font(FontId::proportional(12.5))
                        .color(t.text2),
                );
                ui.add_space(3.0);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if secondary_button(ui, t, "Cancel") {
                    decision = Some(None);
                }
                if pending.can_plan && secondary_button(ui, t, "Only show the plan") {
                    decision = Some(Some(Start::Plan));
                }
                if styled_button(ui, "Allow for this request", t.danger, Color32::WHITE) {
                    decision = Some(Some(Start::Control));
                }
            });
        });
        match decision {
            Some(Some(start)) => {
                self.pending_control = None;
                self.start_task(pending.prompt, &pending.source, ctx, start);
            }
            Some(None) => {
                self.pending_control = None;
                self.give_back(pending.prompt, &pending.source);
                self.toast("Nothing was done.", false);
            }
            None => {}
        }
    }

    /// While Freefall drives, the window shrinks to a small always-on-top
    /// panel, so it says so, can stop it, and is not in its way.
    fn drive_window(&mut self, ctx: &egui::Context) -> bool {
        use egui::ViewportCommand as Cmd;
        let driving = self.running.as_ref().is_some_and(|r| r.drive);
        match (driving, self.full_size) {
            (true, None) => {
                let (maximized, fullscreen) = ctx.input(|i| {
                    let v = i.viewport();
                    (v.maximized == Some(true), v.fullscreen == Some(true))
                });
                self.full_size = Some(FullWindow {
                    size: ctx.screen_rect().size(),
                    maximized,
                    fullscreen,
                });
                // A maximized window keeps its size and would hide the screen
                // from the model.
                ctx.send_viewport_cmd(Cmd::Fullscreen(false));
                ctx.send_viewport_cmd(Cmd::Maximized(false));
                ctx.send_viewport_cmd(Cmd::MinInnerSize(DRIVE_PANEL));
                ctx.send_viewport_cmd(Cmd::InnerSize(DRIVE_PANEL));
                ctx.send_viewport_cmd(Cmd::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            }
            // The desktop may take a moment to restore the window, and ignores
            // a new size until then.
            (true, Some(_)) if ctx.screen_rect().height() > 2.0 * DRIVE_PANEL.y => {
                ctx.send_viewport_cmd(Cmd::Maximized(false));
                ctx.send_viewport_cmd(Cmd::InnerSize(DRIVE_PANEL));
            }
            (false, Some(full)) => {
                self.full_size = None;
                ctx.send_viewport_cmd(Cmd::WindowLevel(egui::WindowLevel::Normal));
                ctx.send_viewport_cmd(Cmd::MinInnerSize(vec2(940.0, 640.0)));
                if full.fullscreen {
                    ctx.send_viewport_cmd(Cmd::Fullscreen(true));
                } else if full.maximized {
                    ctx.send_viewport_cmd(Cmd::Maximized(true));
                } else {
                    ctx.send_viewport_cmd(Cmd::InnerSize(full.size));
                }
            }
            _ => {}
        }
        if !driving {
            return false;
        }
        let t = self.theme;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(t.danger)
                    .inner_margin(Margin::symmetric(14, 12)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Stop")
                                    .font(FontId::proportional(15.0))
                                    .strong()
                                    .color(Color32::BLACK),
                            )
                            .fill(Color32::WHITE)
                            .min_size(vec2(84.0, 48.0)),
                        )
                        .clicked()
                    {
                        self.engine.stop_task();
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Desktop runtime is using your mouse and keyboard")
                            .font(FontId::proportional(14.0))
                            .strong()
                            .color(Color32::WHITE),
                    );
                });
            });
        ctx.request_repaint_after(Duration::from_millis(200));
        true
    }

    fn launch_modal(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some(pending) = self.pending_launch.clone() else {
            return;
        };
        let mut decision: Option<bool> = None;
        // Enter opens and Esc cancels, unless a control has the keyboard.
        if ctx.cumulative_pass_nr() > pending.asked_in && ctx.memory(|m| m.focused().is_none()) {
            if key_pressed_once(ctx, egui::Key::Enter) {
                decision = Some(true);
            } else if key_pressed_once(ctx, egui::Key::Escape) {
                decision = Some(false);
            }
        }
        egui::Modal::new(Id::new("open-these")).show(ctx, |ui| {
            ui.heading("Open these?");
            ui.add_space(4.0);
            ui.set_max_width(480.0);
            let place = pending.plan.place();
            ui.label(
                RichText::new(format!(
                    "You asked: “{}”. This really opens the following on your computer{}{}:",
                    truncate(&pending.prompt, 160),
                    if place.is_empty() { "" } else { ", " },
                    place
                ))
                .font(FontId::proportional(13.5))
                .color(t.text),
            );
            ui.add_space(8.0);
            for target in &pending.plan.targets {
                ui.label(
                    RichText::new(target.label())
                        .font(FontId::proportional(14.0))
                        .strong()
                        .color(t.text),
                );
                ui.label(
                    RichText::new(target.detail())
                        .font(FontId::proportional(12.0))
                        .color(t.text2),
                );
                ui.add_space(4.0);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if secondary_button(ui, t, "Cancel") {
                    decision = Some(false);
                }
                if styled_button(ui, "Open", t.accent, Color32::WHITE) {
                    decision = Some(true);
                }
            });
        });
        match decision {
            Some(true) => {
                self.pending_launch = None;
                self.run_launch(pending, ctx);
            }
            Some(false) => {
                self.pending_launch = None;
                self.give_back(pending.prompt, &pending.source);
                self.toast("Nothing was opened.", false);
            }
            None => {}
        }
    }

    fn consent_modal(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some(pending) = self.pending_consent.clone() else {
            return;
        };
        let mut decision: Option<bool> = None;
        egui::Modal::new(Id::new("provider-consent")).show(ctx, |ui| {
                ui.heading("Privacy notice");
                ui.set_max_width(460.0);
                ui.label(
                    RichText::new(format!(
                        "The desktop runtime will share screen images and task text with {} ({}). Voice commands are transcribed by the configured speech server.",
                        pending.provider_label, pending.provider_detail
                    ))
                    .font(FontId::proportional(13.5))
                    .color(t.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("This consent is remembered for this provider and asked again if you switch providers.")
                        .font(FontId::proportional(12.0))
                        .color(t.text2),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if secondary_button(ui, t, "Cancel") {
                        decision = Some(false);
                    }
                    if styled_button(ui, "Agree & send", t.accent, Color32::WHITE) {
                        decision = Some(true);
                    }
                });
            });
        match decision {
            Some(true) => {
                if !self
                    .config
                    .consented_providers
                    .iter()
                    .any(|p| p == &pending.provider_key)
                {
                    self.config
                        .consented_providers
                        .push(pending.provider_key.clone());
                }
                if let Err(e) = self.config.save() {
                    self.config
                        .consented_providers
                        .retain(|p| p != &pending.provider_key);
                    self.toast(format!("Could not save consent. {e}"), true);
                    return;
                }
                self.engine.update_config(self.config.clone());
                self.pending_consent = None;
                self.run_task(pending.prompt, &pending.source, ctx);
            }
            Some(false) => {
                self.pending_consent = None;
                self.give_back(pending.prompt, &pending.source);
                self.toast("Not sent: provider consent declined.", false);
            }
            None => {}
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, t: &Theme) {
        ui.horizontal_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            if let Some(logo) = self.logo.clone() {
                ui.painter().image(
                    logo.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                paint_logo(ui.painter(), rect);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Ann")
                    .font(FontId::proportional(18.0))
                    .strong()
                    .color(t.text),
            );
            ui.add_space(-4.0);
            ui.label(
                RichText::new("Voice Agent")
                    .font(FontId::proportional(18.0))
                    .color(ORANGE),
            );
            ui.add_space(10.0);
            ui.label(
                RichText::new("Talk, it clicks.")
                    .font(FontId::proportional(12.5))
                    .color(t.text3),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let theme_label = if t.dark { "Light" } else { "Dark" };
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(theme_label)
                                .font(FontId::proportional(12.0))
                                .color(t.text2),
                        )
                        .fill(t.card)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(8)),
                    )
                    .on_hover_text("Toggle dark/light theme")
                    .clicked()
                {
                    self.config.ui.theme = if t.dark {
                        "light".into()
                    } else {
                        "dark".into()
                    };
                    let _ = self.config.save();
                }
                ui.add_space(4.0);
                let model_label = self.config.model_label();
                pill(ui, t, &model_label, Some(t.accent));
                let bridge_ok = self.engine.bridge_status().is_some();
                pill(
                    ui,
                    t,
                    if bridge_ok {
                        "Model gateway ready"
                    } else {
                        "Gateway lazy"
                    },
                    Some(if bridge_ok { t.ok } else { t.text3 }),
                );
                if self.last_whisper_probe.elapsed() >= Duration::from_millis(800) {
                    self.last_whisper_probe = Instant::now();
                    let live_ready = self.engine.whisper_live_ready();
                    if live_ready {
                        self.whisper_ready = true;
                        self.whisper_error = None;
                    } else if self.whisper_ready {
                        self.whisper_ready = false;
                        self.whisper_error = Some("Speech server stopped".into());
                    }
                    if let Some(err) = self.engine.whisper_error() {
                        self.whisper_error = Some(err);
                    }
                }
                pill(
                    ui,
                    t,
                    if self.whisper_ready {
                        "Voice ready"
                    } else if self.whisper_error.is_some() {
                        "Voice error"
                    } else {
                        "Voice starting"
                    },
                    Some(if self.whisper_ready {
                        t.ok
                    } else if self.whisper_error.is_some() {
                        t.danger
                    } else {
                        t.warn
                    }),
                );
            });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, t: &Theme) {
        let width = ui.available_width();
        if ui
            .add(
                egui::Button::new(
                    RichText::new("+  New session")
                        .font(FontId::proportional(14.0))
                        .color(t.btn_primary_fg),
                )
                .fill(t.btn_primary_bg)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(10))
                .min_size(vec2(width, 38.0)),
            )
            .clicked()
        {
            self.new_session(ui.ctx());
        }
        ui.add_space(10.0);

        let nav = [
            (Page::Voice, "Voice", "Talk or type a request"),
            (Page::History, "History", "Saved sessions"),
            (Page::Models, "Models", "Providers & local"),
            (Page::Diagnostics, "Diagnostics", "Paths and health"),
            (Page::Settings, "Settings", "Engine and voice"),
        ];
        for (page, label, hint) in nav {
            let selected = self.page == page;
            let bg = if selected {
                t.row_selected
            } else {
                Color32::TRANSPARENT
            };
            let text_color = if selected { t.text } else { t.text2 };
            let resp = ui.add(
                egui::Button::new(
                    RichText::new(label)
                        .font(FontId::proportional(14.0))
                        .color(text_color),
                )
                .fill(bg)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(9))
                .min_size(vec2(width, 36.0)),
            );
            resp.clone().on_hover_text(hint);
            if resp.clicked() {
                self.page = page;
                if page == Page::Diagnostics {
                    self.refresh_doctor(ui.ctx());
                } else if page == Page::Settings {
                    self.draft = SettingsDraft::from_config(&self.config);
                }
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SESSIONS")
                    .font(FontId::proportional(10.5))
                    .strong()
                    .color(t.text3),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}", self.store.sessions.len()))
                        .font(FontId::proportional(11.0))
                        .color(t.text3),
                );
            });
        });
        ui.add_space(2.0);

        let sessions: Vec<SessionRecord> = self.store.sessions.iter().take(40).cloned().collect();
        if sessions.is_empty() {
            ui.label(
                RichText::new("No sessions yet.")
                    .font(FontId::proportional(12.5))
                    .color(t.text3),
            );
        } else {
            ScrollArea::vertical()
                .id_salt("sidebar-sessions")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for session in sessions {
                        let selected = self.active_session.as_deref() == Some(session.id.as_str());
                        let bg = if selected {
                            t.row_selected
                        } else {
                            Color32::TRANSPARENT
                        };
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(truncate(&session.title, 30))
                                    .font(FontId::proportional(12.5))
                                    .color(t.text),
                            )
                            .fill(bg)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(vec2(width, 30.0)),
                        );
                        if resp.clicked() {
                            self.open_session(session.id.clone());
                        }
                        ui.add_space(-4.0);
                        ui.label(
                            RichText::new(format!(
                                "  {} · {} turns",
                                session
                                    .updated_at
                                    .with_timezone(&chrono::Local)
                                    .format("%m-%d %H:%M"),
                                session.turns.len()
                            ))
                            .font(FontId::proportional(10.5))
                            .color(t.text3),
                        );
                    }
                });
        }

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "v{} · Vendor-neutral model gateway + desktop runtime",
                    env!("CARGO_PKG_VERSION")
                ))
                .font(FontId::proportional(11.0))
                .color(t.text3),
            );
            if let Some(err) = &self.last_error {
                ui.label(
                    RichText::new(truncate(err, 42))
                        .font(FontId::proportional(10.5))
                        .color(t.danger),
                );
            }
        });
    }

    // -----------------------------------------------------------------------
    // Voice page
    // -----------------------------------------------------------------------

    fn voice_page(&mut self, ui: &mut Ui, ctx: &egui::Context, t: &Theme) {
        let (session, turns) = self.active_turns();
        if turns.is_empty() {
            self.hero_view(ui, ctx, t);
        } else {
            self.conversation_view(ui, ctx, t, session, turns);
        }
    }

    fn hero_view(&mut self, ui: &mut Ui, ctx: &egui::Context, t: &Theme) {
        // Keyboard push-to-talk (first Space press when no text field is focused,
        // or Ctrl+Space anywhere). Auto-repeat events are ignored.
        let space = space_pressed_once(ctx);
        let ctrl = ctx.input(|i| i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.mac_cmd);
        let no_focus = ctx.memory(|m| m.focused().is_none());
        if space && (no_focus || ctrl) && !self.question_open() {
            self.toggle_mic(ctx);
        }

        let compact_height = ui.available_height() < 740.0;
        let logo_tex = self.logo.clone();
        ScrollArea::vertical()
            .id_salt("hero-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                ui.add_space(8.0);
                if !compact_height {
                ui.vertical_centered(|ui| {
                    if let Some(logo) = &logo_tex {
                        let (icon_rect, _) = ui.allocate_exact_size(vec2(86.0, 86.0), Sense::hover());
                        ui.painter().image(
                            logo.id(),
                            icon_rect,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        ui.add_space(6.0);
                    }
                    ui.label(RichText::new("Talk, it clicks.").font(FontId::proportional(34.0)).strong().color(t.text));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Ann Voice Agent")
                            .font(FontId::proportional(13.5))
                            .strong()
                            .color(ORANGE),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Press SPACE or tap the mic to start and stop, say what you want, and Ann Voice Agent handles the rest.",
                        )
                        .font(FontId::proportional(14.5))
                        .color(t.text2),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Voice is transcribed on this device · desktop actions run through the configured runtime")
                            .font(FontId::proportional(12.0))
                            .color(t.text3),
                    );
                });
                ui.add_space(18.0);

                }
                // Big microphone button.
                let (row_rect, _) = ui.allocate_exact_size(vec2(avail_w, 188.0), Sense::hover());
                let center = pos2(row_rect.center().x, row_rect.center().y);
                let hit = Rect::from_center_size(center, vec2(168.0, 168.0));
                let mic_resp = ui.interact(hit, Id::new("hero-mic"), Sense::click());
                let recording = matches!(self.voice_phase, VoicePhase::Recording { .. });
                let transcribing = matches!(self.voice_phase, VoicePhase::Transcribing);
                let running = self.running.is_some();
                let time = ctx.input(|i| i.time) as f32;
                draw_mic_button(
                    ui.painter(),
                    center,
                    recording,
                    transcribing || running,
                    mic_resp.hovered(),
                    t,
                    time,
                );
                if mic_resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if mic_resp.clicked() {
                    self.toggle_mic(ctx);
                }

                ui.vertical_centered(|ui| {
                    let (label, color) = match &self.voice_phase {
                        VoicePhase::Idle if running => ("Desktop runtime is working…".to_string(), t.accent_text),
                        VoicePhase::Idle => ("Click the mic or press SPACE to start and stop".to_string(), t.text2),
                        VoicePhase::Recording { started, .. } => {
                            let secs = started.elapsed().as_secs();
                            (format!("Listening… {}:{:02} — press SPACE or click to stop",secs/60,secs%60), t.accent_text)
                        }
                        VoicePhase::Transcribing => ("Transcribing on this device…".to_string(), t.accent_text),
                        VoicePhase::Error(err) => (format!("Voice error: {err}"), t.danger),
                    };
                    ui.label(RichText::new(label).font(FontId::proportional(15.0)).color(color));
                    if let Some(err) = &self.whisper_error {
                        if !matches!(self.voice_phase, VoicePhase::Error(_)) {
                            ui.label(RichText::new(format!("Local Whisper: {err}")).font(FontId::proportional(12.0)).color(t.danger));
                        }
                    }
                    if let Some(last) = &self.transcript_preview {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("“{}”", truncate(last, 140)))
                                .font(FontId::proportional(13.0))
                                .italics()
                                .color(t.text2),
                        );
                    }
                });
                ui.add_space(18.0);

                // Selector row.
                self.selectors_row(ui, t, false);
                ui.add_space(14.0);

                // Composer card.
                let card_w = (avail_w - 48.0).min(820.0);
                ui.horizontal(|ui| {
                    ui.add_space((avail_w - card_w) / 2.0);
                    ui.allocate_ui_with_layout(
                        vec2(card_w, 76.0),
                        Layout::top_down(Align::LEFT),
                        |ui| self.composer_card(ui, t, true),
                    );
                });

                ui.add_space(12.0);
                // Quick prompts (centred row).
                let examples = [
                    "Open the browser and search for today's weather",
                    "Summarize what is on my screen",
                    "Open Gmail and LinkedIn in Chrome",
                ];
                let spacing = ui.spacing().item_spacing.x;
                let total_w: f32 = examples
                    .iter()
                    .map(|example| {
                        let text = format!("“{example}”");
                        ui.fonts(|f| {
                            f.layout_no_wrap(
                                text,
                                FontId::proportional(12.0),
                                Color32::WHITE,
                            )
                            .size()
                            .x
                        }) + 24.0
                    })
                    .sum::<f32>()
                    + spacing * (examples.len().saturating_sub(1) as f32);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Try").font(FontId::proportional(11.0)).color(t.text3));
                    let avail = ui.available_width();
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(((avail - total_w) / 2.0).max(0.0));
                        for example in examples {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("“{example}”"))
                                            .font(FontId::proportional(12.0))
                                            .color(t.text2),
                                    )
                                    .fill(t.card)
                                    .stroke(Stroke::new(1.0, t.border))
                                    .corner_radius(CornerRadius::same(14)),
                                )
                                .clicked()
                            {
                                self.input = example.to_string();
                            }
                        }
                    });
                });
                ui.add_space(24.0);
            });
    }

    fn selectors_row(&mut self, ui: &mut Ui, t: &Theme, compact: bool) {
        let mut changed = false;
        let label_w = |text: &str| {
            ui.fonts(|f| {
                f.layout_no_wrap(text.to_string(), FontId::proportional(12.0), Color32::WHITE)
                    .size()
                    .x
            })
        };
        let mut row_w = 0.0f32;
        if !compact {
            row_w += label_w("Model") + 8.0;
        }
        row_w += if compact { 190.0 } else { 250.0 } + 8.0;
        if !compact {
            row_w += label_w("Mode") + 8.0;
        }
        row_w += if compact { 120.0 } else { 136.0 } + 8.0;
        if self.mode == "background" {
            row_w += if compact { 150.0 } else { 190.0 } + 8.0;
        }
        if self.fake {
            row_w += 68.0 + 8.0;
        }
        let leading = ((ui.available_width() - row_w) / 2.0).max(0.0);
        ui.horizontal(|ui| {
            if !compact {
                ui.add_space(leading);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if !compact {
                    ui.label(
                        RichText::new("Model")
                            .font(FontId::proportional(12.0))
                            .color(t.text3),
                    );
                }
                let current_label = self.config.model_label();
                egui::ComboBox::from_id_salt(if compact {
                    "model-compact"
                } else {
                    "model-hero"
                })
                .width(if compact { 190.0 } else { 250.0 })
                .selected_text(
                    RichText::new(current_label)
                        .font(FontId::proportional(12.5))
                        .color(t.text),
                )
                .show_ui(ui, |ui| {
                    for p in MODEL_PRESETS {
                        let selected = p.id == self.model_id;
                        if ui
                            .selectable_label(
                                selected,
                                RichText::new(format!("{}  ·  {}", p.label, p.provider.label()))
                                    .font(FontId::proportional(12.5))
                                    .color(t.text),
                            )
                            .clicked()
                            && !selected
                        {
                            self.model_id = p.id.to_string();
                            changed = true;
                        }
                    }
                });
                if !compact {
                    ui.label(
                        RichText::new("Mode")
                            .font(FontId::proportional(12.0))
                            .color(t.text3),
                    );
                }
                let mode_label = MODES
                    .iter()
                    .find(|(value, ..)| *value == self.mode)
                    .map_or("Dry run", |(_, label, _)| label);
                egui::ComboBox::from_id_salt(if compact { "mode-compact" } else { "mode-hero" })
                    .width(if compact { 120.0 } else { 136.0 })
                    .selected_text(
                        RichText::new(mode_label)
                            .font(FontId::proportional(12.5))
                            .color(t.text),
                    )
                    .show_ui(ui, |ui| {
                        ui.set_min_width(400.0);
                        for (value, label, what) in MODES {
                            if ui
                                .selectable_label(
                                    self.mode == value,
                                    RichText::new(format!("{label}: {what}"))
                                        .font(FontId::proportional(12.5))
                                        .color(t.text),
                                )
                                .clicked()
                                && self.mode != value
                            {
                                self.mode = value.into();
                                changed = true;
                            }
                        }
                    });
                if self.mode == "background" {
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.private_app)
                            .hint_text("target app (e.g. firefox)")
                            .desired_width(if compact { 150.0 } else { 190.0 })
                            .font(FontId::proportional(12.5)),
                    );
                    let resp=resp.on_hover_text("For Chrome typing, run the browser helper with the page URL, then paste its pid target here. Only the temporary page accepts input.");
                    if resp.changed() {
                        changed = true;
                    }
                }
                if self.fake {
                    pill(ui, t, "fake demo", Some(t.warn));
                }
            });
        });
        if changed {
            self.persist_selectors();
        }
    }

    fn composer_card(&mut self, ui: &mut Ui, t: &Theme, hero: bool) {
        let running = self.running.is_some();
        Frame::new()
            .fill(t.card)
            .stroke(Stroke::new(1.0, t.border))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mic_label = match self.voice_phase {
                        VoicePhase::Recording { .. } => "Stop",
                        _ => "Talk",
                    };
                    let mic_w = if matches!(self.voice_phase, VoicePhase::Recording { .. }) {
                        58.0
                    } else {
                        54.0
                    };
                    let mic_bg = if matches!(self.voice_phase, VoicePhase::Recording { .. }) {
                        t.accent
                    } else {
                        t.card_soft
                    };
                    let mic_fg = if matches!(self.voice_phase, VoicePhase::Recording { .. }) {
                        Color32::WHITE
                    } else {
                        t.text
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(mic_label)
                                    .font(FontId::proportional(12.5))
                                    .color(mic_fg),
                            )
                            .fill(mic_bg)
                            .stroke(Stroke::new(1.0, t.border))
                            .corner_radius(CornerRadius::same(16))
                            .min_size(vec2(mic_w, 36.0)),
                        )
                        .on_hover_text("Start/stop voice recording")
                        .clicked()
                    {
                        self.toggle_mic(ui.ctx());
                    }
                    let hint = if hero {
                        "Or type what you want done…"
                    } else {
                        "Message Ann Voice Agent…"
                    };
                    let edit_w =
                        (ui.available_width() - if running { 99.0 } else { 86.0 }).max(120.0);
                    let input_resp = ui.add(
                        TextEdit::multiline(&mut self.input)
                            .hint_text(hint)
                            .desired_width(edit_w)
                            .desired_rows(if hero { 2 } else { 1 })
                            .frame(false)
                            .font(FontId::proportional(14.0)),
                    );
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                    let send = if running {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Cancel")
                                        .font(FontId::proportional(13.0))
                                        .color(Color32::WHITE),
                                )
                                .fill(t.danger)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(9))
                                .min_size(vec2(72.0, 36.0)),
                            )
                            .clicked()
                        {
                            self.engine.stop_task();
                            self.toast("Stopping task…", false);
                        }
                        false
                    } else {
                        styled_button(ui, "Send", t.accent, Color32::WHITE)
                    };
                    if (send || (enter && input_resp.has_focus() && !self.input.trim().is_empty()))
                        && !running
                    {
                        let text = std::mem::take(&mut self.input);
                        self.run_task(text, "text", ui.ctx());
                    }
                });
                if !hero {
                    ui.add_space(4.0);
                    self.selectors_row(ui, t, true);
                }
            });
    }

    fn conversation_view(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        t: &Theme,
        session: Option<SessionRecord>,
        turns: Vec<Turn>,
    ) {
        let space = space_pressed_once(ctx);
        let ctrl = ctx.input(|i| i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.mac_cmd);
        let no_focus = ctx.memory(|m| m.focused().is_none());
        if space && (no_focus || ctrl) && !self.question_open() {
            self.toggle_mic(ctx);
        }
        let title = session
            .as_ref()
            .map(|s| s.title.clone())
            .unwrap_or_else(|| "Session".into());
        let total_w = ui.available_width();
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(
                RichText::new(truncate(&title, 70))
                    .font(FontId::proportional(17.0))
                    .strong()
                    .color(t.text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                if let Some(s) = &session {
                    ui.label(
                        RichText::new(format!(
                            "{} · {} turn{}",
                            s.updated_at
                                .with_timezone(&chrono::Local)
                                .format("%b %d, %H:%M"),
                            s.turns.len(),
                            if s.turns.len() == 1 { "" } else { "s" }
                        ))
                        .font(FontId::proportional(11.5))
                        .color(t.text3),
                    );
                }
            });
        });
        ui.add_space(6.0);

        let composer_h = 172.0;
        let scroll_h = (ui.available_height() - composer_h).max(140.0);
        let viewport_w = (total_w - 40.0).min(920.0);
        let margin = ((total_w - viewport_w) / 2.0).max(16.0);
        ScrollArea::vertical()
            .id_salt("conversation")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .stick_to_bottom(self.scroll_to_bottom)
            .show(ui, |ui| {
                ui.add_space(6.0);
                for turn in &turns {
                    ui.horizontal(|ui| {
                        ui.add_space(margin);
                        ui.vertical(|ui| {
                            ui.set_width(viewport_w);
                            render_turn(ui, t, turn);
                        });
                    });
                    ui.add_space(8.0);
                }
                ui.add_space(8.0);
            });
        self.scroll_to_bottom = false;

        let status = if self.running.is_some() {
            "Working on your request…".to_string()
        } else {
            match &self.voice_phase {
                VoicePhase::Recording { started, .. } => {
                    format!("Listening… 0:{:02}", started.elapsed().as_secs())
                }
                VoicePhase::Transcribing => "Transcribing on this device…".to_string(),
                _ => String::new(),
            }
        };
        if !status.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.spinner();
                ui.label(
                    RichText::new(&status)
                        .font(FontId::proportional(12.5))
                        .color(t.accent_text),
                );
            });
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            ui.add_space(margin);
            ui.allocate_ui_with_layout(
                vec2(viewport_w, 132.0),
                Layout::top_down(Align::LEFT),
                |ui| self.composer_card(ui, t, false),
            );
        });
    }

    // -----------------------------------------------------------------------
    // History
    // -----------------------------------------------------------------------

    fn history_page(&mut self, ui: &mut Ui, t: &Theme) {
        let mut open_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        let mut clear_all = false;
        let sessions: Vec<SessionRecord> = self.store.sessions.clone();
        let total_w = ui.available_width();
        let content_w = (total_w - 48.0).min(960.0);
        let margin = ((total_w - content_w) / 2.0).max(16.0);
        ScrollArea::vertical().id_salt("history").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(content_w);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("History").font(FontId::proportional(24.0)).strong().color(t.text));
                            ui.label(
                                RichText::new("Every voice and typed request is saved locally with its model, mode and action log.")
                                    .font(FontId::proportional(13.0))
                                    .color(t.text2),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !sessions.is_empty() && secondary_button(ui, t, "Clear all") {
                                clear_all = true;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    if sessions.is_empty() {
                        Frame::new()
                            .fill(t.card)
                            .stroke(Stroke::new(1.0, t.border))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(24))
                            .show(ui, |ui| {
                                ui.label(RichText::new("No sessions yet").font(FontId::proportional(16.0)).color(t.text));
                                ui.label(
                                    RichText::new("Go to Voice and press Enter or tap the mic to start your first request.")
                                        .font(FontId::proportional(13.0))
                                        .color(t.text2),
                                );
                            });
                    }
                    for session in &sessions {
                        let selected = self.active_session.as_deref() == Some(session.id.as_str());
                        let stroke = if selected {
                            Stroke::new(1.5, t.accent)
                        } else {
                            Stroke::new(1.0, t.border)
                        };
                        Frame::new()
                            .fill(t.card)
                            .stroke(stroke)
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(truncate(&session.title, 64))
                                                .font(FontId::proportional(15.0))
                                                .strong()
                                                .color(t.text),
                                        );
                                        let last = session
                                            .turns
                                            .iter()
                                            .rev()
                                            .find_map(|turn| turn.summary.clone())
                                            .unwrap_or_default();
                                        if !last.is_empty() {
                                            ui.label(
                                                RichText::new(truncate(&last, 110))
                                                    .font(FontId::proportional(12.5))
                                                    .color(t.text2),
                                            );
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {} turn{} · {}",
                                                session.id,
                                                session.turns.len(),
                                                if session.turns.len() == 1 { "" } else { "s" },
                                                session.updated_at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
                                            ))
                                            .font(FontId::proportional(11.0))
                                            .color(t.text3),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if secondary_button(ui, t, "Delete") {
                                            delete_id = Some(session.id.clone());
                                        }
                                        if styled_button(ui, "Open", t.accent, Color32::WHITE) {
                                            open_id = Some(session.id.clone());
                                        }
                                    });
                                });
                            });
                        ui.add_space(8.0);
                    }
                });
            });
        });
        if let Some(id) = open_id {
            self.open_session(id);
        }
        if let Some(id) = delete_id {
            if self.running.as_ref().is_some_and(|r| r.session_id == id) {
                self.toast("Cannot delete a session while its task is running.", true);
            } else {
                self.store.delete(&id);
                if self.active_session.as_deref() == Some(id.as_str()) {
                    self.active_session = None;
                }
            }
        }
        if clear_all {
            if self.running.is_some() {
                self.toast("Cannot clear sessions while a task is running.", true);
            } else {
                self.store.clear();
                self.active_session = None;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Models
    // -----------------------------------------------------------------------

    fn models_page(&mut self, ui: &mut Ui, t: &Theme) {
        let total_w = ui.available_width();
        let content_w = (total_w - 48.0).min(920.0);
        let margin = ((total_w - content_w) / 2.0).max(16.0);
        let mut choose: Option<&'static str> = None;
        ScrollArea::vertical().id_salt("models").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(content_w);
                    ui.label(RichText::new("Models").font(FontId::proportional(24.0)).strong().color(t.text));
                    ui.label(
                        RichText::new("Pick any built-in provider preset or Custom provider. Hosted and custom OpenAI-compatible models route through the local model gateway; local Ollama presets talk to Ollama directly.")
                            .font(FontId::proportional(13.0))
                            .color(t.text2),
                    );
                    ui.add_space(14.0);
                    for preset in MODEL_PRESETS {
                        let _ = model_card(ui, t, preset, preset.id == self.model_id, &mut choose);
                        ui.add_space(10.0);
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Tip: switching models takes effect on the next task. The configured desktop runtime restarts with the selected model automatically. Configure Custom provider credentials under Settings → Model provider or ANN_* environment variables.")
                            .font(FontId::proportional(12.0))
                            .color(t.text3),
                    );
                });
            });
        });
        if let Some(id) = choose {
            self.model_id = id.to_string();
            self.persist_selectors();
            if let Some(p) = find_model_preset(id) {
                self.toast(format!("Model set to {}", p.label), false);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Diagnostics
    // -----------------------------------------------------------------------

    fn diagnostics_page(&mut self, ui: &mut Ui, ctx: &egui::Context, t: &Theme) {
        let total_w = ui.available_width();
        let content_w = (total_w - 48.0).min(920.0);
        let margin = ((total_w - content_w) / 2.0).max(16.0);
        let mut refresh = false;
        let mut open_logs = false;
        ScrollArea::vertical().id_salt("diagnostics").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_width(content_w);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Diagnostics").font(FontId::proportional(24.0)).strong().color(t.text));
                            ui.label(
                                RichText::new("Model provider, local gateway, desktop runtime, Whisper and the selected model.")
                                    .font(FontId::proportional(13.0))
                                    .color(t.text2),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if secondary_button(ui, t, if self.doctor_loading { "Checking…" } else { "Refresh" }) {
                                refresh = true;
                            }
                        });
                    });
                    ui.add_space(12.0);
                    if !self.doctor_loaded {
                        Frame::new()
                            .fill(t.card)
                            .stroke(Stroke::new(1.0, t.border))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::same(18))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if self.doctor_loading {
                                        ui.spinner();
                                    }
                                    ui.label(
                                        RichText::new(if self.doctor_loading {
                                            "Running checks…"
                                        } else {
                                            "Press Refresh to run diagnostics."
                                        })
                                        .font(FontId::proportional(13.0))
                                        .color(t.text2),
                                    );
                                });
                            });
                    }
                    for check in &self.checks {
                        let color = match check.status {
                            CheckStatus::Ok => t.ok,
                            CheckStatus::Warn => t.warn,
                            CheckStatus::Fail => t.danger,
                            CheckStatus::Unknown => t.text3,
                        };
                        Frame::new()
                            .fill(t.card)
                            .stroke(Stroke::new(1.0, t.border))
                            .corner_radius(CornerRadius::same(11))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (dot, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    ui.painter().circle_filled(dot.center(), 8.0, color);
                                    ui.painter().text(
                                        dot.center(),
                                        Align2::CENTER_CENTER,
                                        check.status.symbol(),
                                        FontId::proportional(10.0),
                                        Color32::WHITE,
                                    );
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&check.label)
                                                .font(FontId::proportional(13.5))
                                                .strong()
                                                .color(t.text),
                                        );
                                        ui.label(
                                            RichText::new(&check.detail)
                                                .font(FontId::proportional(12.0))
                                                .color(t.text2),
                                        );
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("App log").font(FontId::proportional(14.0)).strong().color(t.text));
                        if secondary_button(ui, t, "Open logs folder") {
                            open_logs = true;
                        }
                    });
                    let app_log = self.engine.app_log_tail(12);
                    Frame::new()
                        .fill(t.code_bg)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(if app_log.trim().is_empty() {
                                    "Errors and finished requests appear here.".to_string()
                                } else {
                                    app_log
                                })
                                .font(FontId::monospace(11.5))
                                .color(t.text2),
                            );
                        });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Brain log").font(FontId::proportional(14.0)).strong().color(t.text));
                    let log = self.engine.brain_log_tail(40);
                    Frame::new()
                        .fill(t.code_bg)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ScrollArea::vertical().id_salt("brain-log").max_height(180.0).show(ui, |ui| {
                                if log.trim().is_empty() {
                                    ui.label(
                                        RichText::new("The brain log appears after the first task starts the brain.")
                                            .font(FontId::monospace(11.5))
                                            .color(t.text3),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(log)
                                            .font(FontId::monospace(11.5))
                                            .color(t.text2),
                                    );
                                }
                            });
                        });
                    ui.add_space(16.0);
                });
            });
        });
        if refresh {
            self.refresh_doctor(ctx);
        }
        if open_logs {
            // Off the drawing thread: the file manager can take a moment.
            let engine = self.engine.clone();
            std::thread::spawn(move || {
                if let Err(err) = launcher::open_folder(&engine.config().logs_dir()) {
                    engine.log("logs", &format!("could not open the folder: {err:#}"));
                }
            });
        }
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    fn settings_page(&mut self, ui: &mut Ui, ctx: &egui::Context, t: &Theme) {
        let total_w = ui.available_width();
        let content_w = (total_w - 48.0).min(860.0);
        let margin = ((total_w - content_w) / 2.0).max(16.0);
        let mut save = false;
        let mut reset = false;
        let mut open_config = false;
        let mut copy_path: Option<String> = None;
        ScrollArea::vertical()
            .id_salt("settings")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_width(content_w);
                        ui.label(
                            RichText::new("Settings")
                                .font(FontId::proportional(24.0))
                                .strong()
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(
                                "Changes are saved to the same config file used by the CLI and UI.",
                            )
                            .font(FontId::proportional(13.0))
                            .color(t.text2),
                        );
                        ui.add_space(14.0);

                        section(ui, t, "Agent", |ui| {
                            ui.horizontal(|ui| {
                                ui.checkbox(
                                    &mut self.draft.fake,
                                    "Fake demo mode (fixture screen, no real input)",
                                );
                            });
                            field_row(
                                ui,
                                t,
                                "Task timeout (seconds)",
                                &mut self.draft.timeout,
                                120.0,
                            );
                            field_row(ui, t, "Brain port", &mut self.draft.brain_port, 120.0);
                            field_row(
                                ui,
                                t,
                                "Model gateway port",
                                &mut self.draft.bridge_port,
                                120.0,
                            );
                            field_row(
                                ui,
                                t,
                                "Whisper language",
                                &mut self.draft.whisper_language,
                                120.0,
                            );
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Theme")
                                        .font(FontId::proportional(12.5))
                                        .color(t.text2),
                                );
                                egui::ComboBox::from_id_salt("theme-combo")
                                    .width(140.0)
                                    .selected_text(
                                        RichText::new(&self.draft.theme)
                                            .font(FontId::proportional(12.5))
                                            .color(t.text),
                                    )
                                    .show_ui(ui, |ui| {
                                        for value in ["dark", "light"] {
                                            if ui
                                                .selectable_label(
                                                    self.draft.theme == value,
                                                    RichText::new(value)
                                                        .font(FontId::proportional(12.5))
                                                        .color(t.text),
                                                )
                                                .clicked()
                                            {
                                                self.draft.theme = value.into();
                                            }
                                        }
                                    });
                            });
                        });
                        ui.add_space(10.0);

                        section(ui, t, "Model provider (Custom preset)", |ui| {
                            ui.label(
                                RichText::new("Works with any OpenAI-compatible endpoint. Used when the selected model is Custom provider.")
                                    .font(FontId::proportional(12.0))
                                    .color(t.text3),
                            );
                            field_row(ui, t, "Base URL", &mut self.draft.provider_base_url, 420.0);
                            field_row(ui, t, "Model id", &mut self.draft.provider_model, 420.0);
                            field_row(ui, t, "Provider label", &mut self.draft.provider_label, 420.0);
                            field_row(ui, t, "API key", &mut self.draft.provider_api_key, 420.0);
                        });
                        ui.add_space(10.0);

                        section(ui, t, "Desktop runtime", |ui| {
                            ui.label(
                                RichText::new("Use the Freefall adapter or a custom command backend. Command backends receive the task as the last argument and ANN_RUNTIME_* environment variables.")
                                    .font(FontId::proportional(12.0))
                                    .color(t.text3),
                            );
                            field_row(
                                ui,
                                t,
                                "Backend (freefall/command)",
                                &mut self.draft.runtime_backend,
                                140.0,
                            );
                            field_row(
                                ui,
                                t,
                                "Runtime command",
                                &mut self.draft.runtime_command,
                                520.0,
                            );
                            field_row(
                                ui,
                                t,
                                "Runtime args",
                                &mut self.draft.runtime_args,
                                520.0,
                            );
                            field_row(
                                ui,
                                t,
                                "Freefall AppRun (adapter)",
                                &mut self.draft.apprun,
                                520.0,
                            );
                            field_row(
                                ui,
                                t,
                                "Recorder (pw-record)",
                                &mut self.draft.recorder,
                                520.0,
                            );
                        });
                        ui.add_space(10.0);

                        section(ui, t, "Voice (local Whisper)", |ui| {
                            field_row(
                                ui,
                                t,
                                "Whisper server binary",
                                &mut self.draft.whisper_binary,
                                520.0,
                            );
                            field_row(ui, t, "Whisper model", &mut self.draft.whisper_model, 520.0);
                        });
                        ui.add_space(10.0);

                        section(ui, t, "Storage", |ui| {
                            path_row(
                                ui,
                                t,
                                "Config file",
                                &self.config.config_file_path().display().to_string(),
                            );
                            path_row(
                                ui,
                                t,
                                "Sessions file",
                                &self.store.path().display().to_string(),
                            );
                            path_row(
                                ui,
                                t,
                                "Data directory",
                                &self.config.data_dir().display().to_string(),
                            );
                            path_row(
                                ui,
                                t,
                                "Generated runtime config",
                                &self
                                    .config
                                    .data_dir()
                                    .join("runtime.toml")
                                    .display()
                                    .to_string(),
                            );
                            path_row(
                                ui,
                                t,
                                "Runtime log",
                                &self.engine.brain_log_path().display().to_string(),
                            );
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if secondary_button(ui, t, "Copy config path") {
                                    copy_path =
                                        Some(self.config.config_file_path().display().to_string());
                                }
                                if secondary_button(ui, t, "Open config folder") {
                                    open_config = true;
                                }
                            });
                        });
                        ui.add_space(14.0);

                        ui.horizontal(|ui| {
                            if styled_button(ui, "Save & apply", t.accent, Color32::WHITE) {
                                save = true;
                            }
                            if secondary_button(ui, t, "Reset draft") {
                                reset = true;
                            }
                        });
                        ui.add_space(24.0);
                    });
                });
            });
        if reset {
            self.draft = SettingsDraft::from_config(&self.config);
            self.toast("Draft reset to the saved configuration.", false);
        }
        if copy_path.is_some() {
            ctx.copy_text(copy_path.unwrap_or_default());
            self.toast("Copied path to clipboard.", false);
        }
        if open_config {
            if let Some(parent) = self.config.config_file_path().parent() {
                let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
            }
        }
        if save {
            match self.apply_settings() {
                Ok(()) => {
                    self.toast("Settings saved and applied.", false);
                    self.draft = SettingsDraft::from_config(&self.config);
                }
                Err(err) => self.toast(format!("Settings: {err:#}"), true),
            }
        }
    }

    fn apply_settings(&mut self) -> Result<()> {
        let mut cfg = self.config.clone();
        cfg.fake = self.draft.fake;
        cfg.task_timeout_secs = self
            .draft
            .timeout
            .trim()
            .parse()
            .map_err(|_| anyhow!("timeout must be an integer"))?;
        cfg.brain_port = self
            .draft
            .brain_port
            .trim()
            .parse()
            .map_err(|_| anyhow!("brain port must be 1-65535"))?;
        cfg.bridge_port = self
            .draft
            .bridge_port
            .trim()
            .parse()
            .map_err(|_| anyhow!("bridge port must be 1-65535"))?;
        cfg.whisper.language = self.draft.whisper_language.trim().to_string();
        cfg.ui.theme = match self.draft.theme.as_str() {
            "light" => "light".into(),
            _ => "dark".into(),
        };
        cfg.runtime.backend = crate::config::RuntimeBackend::parse(&self.draft.runtime_backend)?;
        cfg.runtime.command = non_empty_path(&self.draft.runtime_command);
        cfg.runtime.args = self
            .draft
            .runtime_args
            .split_whitespace()
            .map(str::to_string)
            .collect();
        cfg.runtime.apprun = non_empty_path(&self.draft.apprun);
        cfg.provider.label = self.draft.provider_label.trim().to_string();
        cfg.provider.base_url = self.draft.provider_base_url.trim().to_string();
        cfg.provider.model = self.draft.provider_model.trim().to_string();
        cfg.provider.api_key = if self.draft.provider_api_key.trim().is_empty() {
            None
        } else {
            Some(self.draft.provider_api_key.trim().to_string())
        };
        cfg.whisper.binary = PathBuf::from(self.draft.whisper_binary.trim());
        cfg.whisper.model = PathBuf::from(self.draft.whisper_model.trim());
        cfg.recorder = PathBuf::from(self.draft.recorder.trim());
        cfg.model = self.model_id.clone();
        cfg.mode = self.mode.clone();
        cfg.private_app = if self.private_app.trim().is_empty() {
            None
        } else {
            Some(self.private_app.trim().to_string())
        };
        cfg.validate()?;
        let path = cfg.save()?;
        self.config = cfg.clone();
        self.fake = cfg.fake;
        self.engine.update_config(cfg);
        self.applied_theme_key.clear();
        let _ = path;
        Ok(())
    }
}

impl Drop for UiApp {
    fn drop(&mut self) {
        self.engine.shutdown();
    }
}

impl eframe::App for UiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        self.update_page(ctx);
    }
}

fn theme_is_dark(theme: &str) -> bool {
    !matches!(theme.trim().to_ascii_lowercase().as_str(), "light")
}

fn non_empty_path(raw: &str) -> Option<std::path::PathBuf> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| std::path::PathBuf::from(trimmed))
}

fn section(ui: &mut Ui, t: &Theme, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.label(
        RichText::new(title.to_uppercase())
            .font(FontId::proportional(11.0))
            .strong()
            .color(t.text3),
    );
    ui.add_space(4.0);
    Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
}

fn field_row(ui: &mut Ui, t: &Theme, label: &str, value: &mut String, width: f32) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(FontId::proportional(12.5))
                .color(t.text2),
        );
        ui.add(
            TextEdit::singleline(value)
                .desired_width(width)
                .font(FontId::proportional(12.5)),
        );
    });
}

fn path_row(ui: &mut Ui, t: &Theme, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(FontId::proportional(12.5))
                .color(t.text2),
        );
        ui.label(
            RichText::new(value)
                .font(FontId::monospace(11.5))
                .color(t.text3),
        );
    });
}

fn draw_mic_button(
    painter: &egui::Painter,
    center: Pos2,
    recording: bool,
    busy: bool,
    hovered: bool,
    t: &Theme,
    time: f32,
) {
    let base_r = if hovered { 74.0 } else { 70.0 } + if hovered { 2.0 } else { 0.0 };
    if recording {
        let pulse = (time * 4.0).sin() * 0.5 + 0.5;
        let ring_color = Color32::from_rgba_unmultiplied(
            t.accent.r(),
            t.accent.g(),
            t.accent.b(),
            (70.0 + pulse * 90.0) as u8,
        );
        painter.circle_filled(center, base_r + 18.0 + pulse * 8.0, ring_color);
        painter.circle_stroke(center, base_r + 6.0, Stroke::new(2.0, t.accent));
    } else if hovered {
        painter.circle_filled(center, base_r + 8.0, t.accent_soft);
    }
    let fill = if recording {
        t.accent
    } else if busy {
        t.card_soft
    } else {
        t.accent
    };
    painter.circle_filled(center, base_r, fill);
    if recording {
        // Stop square.
        let r = Rect::from_center_size(center, vec2(30.0, 30.0));
        painter.rect_filled(r, CornerRadius::same(6), Color32::WHITE);
    } else if busy {
        // Spinner-like arc rings.
        let radius = 26.0;
        painter.circle_stroke(center, radius, Stroke::new(3.0, t.border));
        let start = time * 3.0;
        let pts: Vec<Pos2> = (0..=18)
            .map(|i| {
                let a = start + (i as f32 / 18.0) * std::f32::consts::PI * 1.2;
                center + vec2(a.cos() * radius, a.sin() * radius)
            })
            .collect();
        painter.add(Shape::line(pts, Stroke::new(3.0, t.accent)));
    } else {
        // Microphone capsule + stand.
        let white = Color32::WHITE;
        let capsule = Rect::from_center_size(center + vec2(0.0, -9.0), vec2(18.0, 32.0));
        painter.rect_filled(capsule, CornerRadius::same(9), white);
        // Arc around bottom of capsule.
        let pts: Vec<Pos2> = (0..=20)
            .map(|i| {
                let a = std::f32::consts::PI * (0.05 + 0.9 * i as f32 / 20.0);
                center + vec2(a.cos() * 19.0, 7.0 + a.sin() * 17.0)
            })
            .collect();
        painter.add(Shape::line(pts, Stroke::new(2.8, white)));
        painter.line_segment(
            [center + vec2(0.0, 24.0), center + vec2(0.0, 34.0)],
            Stroke::new(2.8, white),
        );
        painter.line_segment(
            [center + vec2(-11.0, 34.0), center + vec2(11.0, 34.0)],
            Stroke::new(2.8, white),
        );
    }
    if recording {
        // recording tick marks around the ring
        for i in 0..24 {
            let a = i as f32 / 24.0 * std::f32::consts::TAU;
            let p1 = center + vec2(a.cos(), a.sin()) * (base_r + 12.0);
            let p2 = center + vec2(a.cos(), a.sin()) * (base_r + 16.0);
            painter.line_segment([p1, p2], Stroke::new(1.5, t.accent));
        }
    }
}

fn render_turn(ui: &mut Ui, t: &Theme, turn: &Turn) {
    // User request bubble (right aligned).
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        Frame::new()
            .fill(t.bubble)
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_max_width(620.0);
                if turn.source == "voice" {
                    ui.label(
                        RichText::new("VOICE REQUEST")
                            .font(FontId::proportional(9.5))
                            .strong()
                            .color(t.text3),
                    );
                }
                ui.label(
                    RichText::new(&turn.prompt)
                        .font(FontId::proportional(14.0))
                        .color(t.text),
                );
            });
    });
    ui.add_space(6.0);

    // Assistant / task card.
    let status_color = match turn.status.as_str() {
        _ if turn.is_simulated() => t.warn,
        "completed" => t.ok,
        "failed" => t.danger,
        "running" => t.accent,
        "cancelled" | "interrupted" => t.warn,
        _ => t.text3,
    };
    let status_label = turn.outcome_label();
    let direct = turn.mode == crate::engine::DIRECT_MODE;
    Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, status_color);
                ui.label(
                    RichText::new("Ann Voice Agent")
                        .font(FontId::proportional(13.5))
                        .strong()
                        .color(t.text),
                );
                ui.label(
                    RichText::new(format!("{status_label} · {}", turn.model_label))
                        .font(FontId::proportional(11.5))
                        .color(t.text3),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {}{}",
                            turn.started_at
                                .with_timezone(&chrono::Local)
                                .format("%H:%M:%S"),
                            turn.mode,
                            turn.duration_ms
                                .gt(&0)
                                .then(|| format!(" · {}", format_duration(turn.duration_ms)))
                                .unwrap_or_default()
                        ))
                        .font(FontId::proportional(11.0))
                        .color(t.text3),
                    );
                });
            });
            if turn.is_running() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(if direct {
                            "Opening…"
                        } else {
                            "Waiting for desktop runtime…"
                        })
                        .font(FontId::proportional(12.5))
                        .color(t.accent_text),
                    );
                });
            }
            if let Some(summary) = &turn.summary {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(summary)
                        .font(FontId::proportional(14.5))
                        .color(t.text),
                );
            }
            if turn.is_simulated() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(SIMULATED_HINT)
                        .font(FontId::proportional(12.5))
                        .color(t.text2),
                );
            }
            if let Some(error) = &turn.error {
                if !error.trim().is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(error)
                            .font(FontId::proportional(12.5))
                            .color(t.danger),
                    );
                }
            }
            if !turn.lines.is_empty() {
                ui.add_space(4.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!("Action log ({} lines)", turn.lines.len()))
                        .font(FontId::proportional(12.0))
                        .color(t.text2),
                )
                .id_salt(&turn.id)
                .default_open(turn.is_running() || turn.status == "failed")
                .show(ui, |ui| {
                    Frame::new()
                        .fill(t.code_bg)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ScrollArea::vertical()
                                .id_salt(format!("log-{}", turn.id))
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    for line in &turn.lines {
                                        let color =
                                            if line.contains("error") || line.contains("failed") {
                                                t.danger
                                            } else if line.starts_with("say:") {
                                                t.ok
                                            } else if line.starts_with('·') {
                                                t.accent_text
                                            } else {
                                                t.text2
                                            };
                                        ui.label(
                                            RichText::new(line)
                                                .font(FontId::monospace(11.5))
                                                .color(color),
                                        );
                                    }
                                });
                        });
                });
            }
        });
}

fn model_card<'a>(
    ui: &mut Ui,
    t: &Theme,
    preset: &'a ModelPreset,
    selected: bool,
    choose: &mut Option<&'static str>,
) -> egui::Response {
    let stroke = if selected {
        Stroke::new(1.5, t.accent)
    } else {
        Stroke::new(1.0, t.border)
    };
    let mut clicked = false;
    let resp = Frame::new()
        .fill(t.card)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(preset.label)
                                .font(FontId::proportional(16.0))
                                .strong()
                                .color(t.text),
                        );
                        Frame::new()
                            .fill(if preset.provider.uses_bridge() {
                                t.accent_soft
                            } else {
                                t.card_soft
                            })
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(preset.provider.label())
                                        .font(FontId::proportional(10.5))
                                        .color(t.accent_text),
                                );
                            });
                        if selected {
                            ui.label(
                                RichText::new("• current")
                                    .font(FontId::proportional(11.0))
                                    .color(t.ok),
                            );
                        }
                    });
                    ui.label(
                        RichText::new(format!("{}  ·  id {}", preset.model, preset.id))
                            .font(FontId::monospace(11.5))
                            .color(t.text3),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(preset.detail)
                            .font(FontId::proportional(12.5))
                            .color(t.text2),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if selected {
                        ui.label(
                            RichText::new("Selected")
                                .font(FontId::proportional(12.5))
                                .color(t.ok),
                        );
                    } else if styled_button(ui, "Use model", t.accent, Color32::WHITE) {
                        clicked = true;
                    }
                });
            });
        })
        .response;
    if clicked {
        *choose = Some(preset.id);
    }
    resp
}

#[cfg(test)]
mod regressions {
    use super::*;
    #[test]
    fn layout_and_consent() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            data_dir: Some(dir.path().join("data")),
            config_path: Some(dir.path().join("config.json")),
            ..Default::default()
        };
        cfg.whisper.auto_start = false;
        let ctx = egui::Context::default();
        let mut app = UiApp::from_context(&ctx, cfg);
        for (w, h) in [(1280., 860.), (940., 640.)] {
            app.toast("Test status", true);
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| app.update_page(ctx));
                texts = out
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        Shape::Text(t) => {
                            Some((t.galley.text().to_string(), t.pos, t.galley.size()))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
            }
            let find = |prefix: &str| {
                texts
                    .iter()
                    .find(|(label, _, _)| label.starts_with(prefix))
                    .unwrap_or_else(|| panic!("missing {prefix}: {texts:?}"))
            };
            let (_, status, sz) = find("Test status");
            let (_, composer, _) = find("Or type");
            assert!(status.y + sz.y < composer.y);
            let (_, model, _) = texts.iter().find(|(s, _, _)| s == "Model").unwrap();
            let (_, mode, ms) = find("Dry run");
            assert!(
                ((model.x + mode.x + ms.x + 100.) / 2.0 - (w + 258.) / 2.0).abs() < 65.0,
                "{model:?} {mode:?}"
            );
            assert!(find("Try").1.x > 300.);
        }
        app.run_task("test only".to_string(), "text", &ctx);
        assert!(app.pending_consent.is_some() && app.running.is_none());
        assert!(app.engine.brain_port().is_none());
    }

    #[test]
    fn space_starts_once_despite_auto_repeat() {
        let ctx = egui::Context::default();
        let mut count = 0;
        for i in 0..22 {
            let event = egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: i < 21,
                repeat: i > 0 && i < 21,
                modifiers: Default::default(),
            };
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                if space_pressed_once(ctx) {
                    count += 1;
                }
            });
        }
        assert_eq!(count, 1);
    }
}

// Opt-in integration check. Input comes from a fixture file. No real screen,
// microphone, signed-in profile, or hosted planner is used.
#[cfg(test)]
mod speech_integration {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::thread::sleep;

    #[test]
    #[ignore = "requires the installed Freefall runtime, local Whisper and FF_TEST_WAV"]
    fn repeated_desktop_speech_with_server_recovery() {
        let sample = std::env::var("FF_TEST_WAV").unwrap();
        assert!(std::path::Path::new(&sample).is_file());
        let dir = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
            p
        };
        let mut cfg = Config {
            fake: true,
            mode: "dry-run".into(),
            model: "deepseek-flash-fast".into(),
            data_dir: Some(dir.path().join("data")),
            config_path: Some(dir.path().join("config.json")),
            brain_port: 19775,
            bridge_port: 19776,
            ..Config::default()
        };
        cfg.recorder = script(
            "test-recorder",
            r#"#!/usr/bin/python3
import os,signal,sys,shutil
signal.signal(signal.SIGINT,lambda *_:sys.exit(0))
shutil.copyfile(os.environ["FF_TEST_WAV"],sys.argv[-1])
signal.pause()
"#,
        );
        // This opt-in integration test expects a running OpenAI-compatible
        // endpoint configured through ANN_BASE_URL / ANN_MODEL (or config).
        cfg.model = "custom".into();
        cfg.provider.base_url = std::env::var("ANN_BASE_URL").unwrap_or_default();
        cfg.provider.model = std::env::var("ANN_MODEL").unwrap_or_else(|_| "mock-planner".into());
        cfg.provider.api_key = std::env::var("ANN_API_KEY").ok();
        let ctx = egui::Context::default();
        let mut app = UiApp::from_context(&ctx, cfg);
        let wait = |app: &mut UiApp, ready: fn(&UiApp) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                app.poll_events(&ctx);
                if ready(app) {
                    break;
                }
                assert!(Instant::now() < deadline, "{:?}", app.toast);
                sleep(Duration::from_millis(50));
            }
        };
        wait(&mut app, |a| a.whisper_ready);
        sleep(Duration::from_secs(2));
        assert!(app.engine.whisper_live_ready());
        let mut brain = None;
        for i in 0..3 {
            if i == 1 {
                // End only the Whisper child created by this test instance.
                app.engine.end_test_whisper();
                assert!(!app.engine.whisper_live_ready());
            }
            app.toggle_mic(&ctx);
            let VoicePhase::Recording {
                recording: Some(rec),
                ..
            } = &app.voice_phase
            else {
                panic!("mic failed")
            };
            let file = rec.path().to_path_buf();
            sleep(Duration::from_millis(450));
            app.toggle_mic(&ctx);
            wait(&mut app, |a| {
                matches!(a.voice_phase, VoicePhase::Idle) && a.running.is_none()
            });
            assert!(!file.exists());
            let t = app.store.latest().unwrap().turns.last().unwrap();
            assert_eq!(t.status, "completed", "{:?}", t.error);
            assert!(t.prompt.to_lowercase().contains("alan turing"));
            assert!(t.lines.iter().any(|l| l.contains("brain verified")));
            let port = app.engine.brain_port().unwrap();
            assert_eq!(*brain.get_or_insert(port), port);
        }
        assert_eq!(app.store.latest().unwrap().turns.len(), 3);
    }
}
