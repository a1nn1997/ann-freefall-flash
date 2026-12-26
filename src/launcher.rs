//! Opens websites and installed apps directly.
//!
//! Freefall's Linux client cannot open apps or websites, so requests that ask
//! for nothing else ("open gmail and linkedin in chrome") are handled here,
//! after the user confirms the exact list. Anything the parser does not fully
//! understand returns `None` and goes to Freefall as before.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};

use crate::config::{home_dir, which, xdg_data_home};

const MAX_TARGETS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Chromium,
    Firefox,
    Brave,
    Edge,
    Vivaldi,
}

impl Browser {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "chrome" | "google chrome" => Self::Chrome,
            "chromium" => Self::Chromium,
            "firefox" | "mozilla firefox" => Self::Firefox,
            "brave" => Self::Brave,
            "edge" | "microsoft edge" => Self::Edge,
            "vivaldi" => Self::Vivaldi,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Chromium => "Chromium",
            Self::Firefox => "Firefox",
            Self::Brave => "Brave",
            Self::Edge => "Edge",
            Self::Vivaldi => "Vivaldi",
        }
    }

    fn commands(self) -> &'static [&'static str] {
        match self {
            Self::Chrome => &["google-chrome", "google-chrome-stable", "com.google.Chrome"],
            Self::Chromium => &["chromium", "chromium-browser", "org.chromium.Chromium"],
            Self::Firefox => &["firefox", "org.mozilla.firefox"],
            Self::Brave => &["brave-browser", "brave", "com.brave.Browser"],
            Self::Edge => &[
                "microsoft-edge",
                "microsoft-edge-stable",
                "com.microsoft.Edge",
            ],
            Self::Vivaldi => &["vivaldi", "vivaldi-stable", "com.vivaldi.Vivaldi"],
        }
    }

    fn binary(self) -> Option<PathBuf> {
        let extra = [
            PathBuf::from("/var/lib/flatpak/exports/bin"),
            xdg_data_home().join("flatpak/exports/bin"),
            PathBuf::from("/snap/bin"),
        ];
        self.commands().iter().find_map(|name| {
            which(name).or_else(|| extra.iter().map(|d| d.join(name)).find(|p| p.is_file()))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub exec: String,
    pub terminal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Web { label: String, url: String },
    App(DesktopApp),
    Browser(Browser),
    DefaultBrowser,
}

impl Target {
    pub fn label(&self) -> &str {
        match self {
            Self::Web { label, .. } => label,
            Self::App(app) => &app.name,
            Self::Browser(b) => b.label(),
            Self::DefaultBrowser => "your default browser",
        }
    }

    /// What exactly will be opened, for the confirmation.
    pub fn detail(&self) -> String {
        match self {
            Self::Web { url, .. } => url.clone(),
            Self::App(app) => app.path.display().to_string(),
            Self::Browser(_) | Self::DefaultBrowser => "browser".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub targets: Vec<Target>,
    /// The browser the user named; `None` uses the default one.
    pub browser: Option<Browser>,
    pub new_window: bool,
}

impl LaunchPlan {
    pub fn place(&self) -> String {
        if !self.targets.iter().any(|t| matches!(t, Target::Web { .. })) {
            return String::new();
        }
        match self.browser {
            Some(b) => format!("in {}", b.label()),
            None => "in your default browser".into(),
        }
    }

    pub fn names(&self) -> String {
        let names: Vec<&str> = self.targets.iter().map(Target::label).collect();
        match names.as_slice() {
            [] => String::new(),
            [one] => (*one).to_string(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        }
    }
}

const SITES: &[(&str, &str, &str)] = &[
    ("gmail", "Gmail", "https://mail.google.com/"),
    ("g mail", "Gmail", "https://mail.google.com/"),
    ("google mail", "Gmail", "https://mail.google.com/"),
    ("google", "Google", "https://www.google.com/"),
    ("google drive", "Google Drive", "https://drive.google.com/"),
    ("google docs", "Google Docs", "https://docs.google.com/"),
    (
        "google sheets",
        "Google Sheets",
        "https://sheets.google.com/",
    ),
    (
        "google slides",
        "Google Slides",
        "https://slides.google.com/",
    ),
    (
        "google calendar",
        "Google Calendar",
        "https://calendar.google.com/",
    ),
    ("google maps", "Google Maps", "https://www.google.com/maps"),
    ("google meet", "Google Meet", "https://meet.google.com/"),
    (
        "google photos",
        "Google Photos",
        "https://photos.google.com/",
    ),
    (
        "google translate",
        "Google Translate",
        "https://translate.google.com/",
    ),
    ("youtube", "YouTube", "https://www.youtube.com/"),
    ("you tube", "YouTube", "https://www.youtube.com/"),
    ("linkedin", "LinkedIn", "https://www.linkedin.com/"),
    ("linked in", "LinkedIn", "https://www.linkedin.com/"),
    ("github", "GitHub", "https://github.com/"),
    ("git hub", "GitHub", "https://github.com/"),
    ("gitlab", "GitLab", "https://gitlab.com/"),
    (
        "stack overflow",
        "Stack Overflow",
        "https://stackoverflow.com/",
    ),
    (
        "stackoverflow",
        "Stack Overflow",
        "https://stackoverflow.com/",
    ),
    ("facebook", "Facebook", "https://www.facebook.com/"),
    ("instagram", "Instagram", "https://www.instagram.com/"),
    ("twitter", "X (Twitter)", "https://x.com/"),
    ("reddit", "Reddit", "https://www.reddit.com/"),
    ("whatsapp", "WhatsApp Web", "https://web.whatsapp.com/"),
    ("whatsapp web", "WhatsApp Web", "https://web.whatsapp.com/"),
    ("amazon", "Amazon", "https://www.amazon.com/"),
    ("netflix", "Netflix", "https://www.netflix.com/"),
    ("spotify", "Spotify", "https://open.spotify.com/"),
    ("wikipedia", "Wikipedia", "https://www.wikipedia.org/"),
    ("chatgpt", "ChatGPT", "https://chatgpt.com/"),
    ("claude", "Claude", "https://claude.ai/"),
    ("outlook", "Outlook", "https://outlook.live.com/"),
    ("notion", "Notion", "https://www.notion.so/"),
    ("figma", "Figma", "https://www.figma.com/"),
];

/// Endings that make a bare word such as `example.com` a web address. File
/// endings that are also real domains (`.md`, `.zip`, `.sh`) are left out.
const WEB_ENDINGS: &[&str] = &[
    "com", "org", "net", "io", "in", "co", "ai", "dev", "app", "gov", "edu", "uk", "us", "eu",
    "de", "fr", "nl", "ie", "sg", "au", "ca", "jp", "me", "tv", "info", "xyz", "so",
];

/// Words that add nothing to what should be opened.
const FILLER: &[&str] = &[
    "a",
    "an",
    "the",
    "my",
    "me",
    "for",
    "in",
    "on",
    "into",
    "to",
    "at",
    "up",
    "and",
    "&",
    "also",
    "plus",
    "both",
    "new",
    "separate",
    "different",
    "tab",
    "tabs",
    "website",
    "websites",
    "site",
    "sites",
    "page",
    "pages",
    "web",
    "app",
    "application",
    "account",
    "homepage",
    "please",
    "one",
    "two",
    "three",
    "four",
    "five",
    "1",
    "2",
    "3",
    "4",
    "5",
    "too",
    "open",
    "launch",
    "using",
    "with",
    "via",
];

const POLITE: &[&str] = &[
    "please",
    "can you",
    "could you",
    "would you",
    "will you",
    "hey",
    "hi",
    "ok",
    "okay",
    "ann",
    "now",
    "just",
];

const OPEN_VERBS: &[&str] = &[
    "open up",
    "open",
    "launch",
    "start",
    "go to",
    "visit",
    "take me to",
];

/// Words after "and"/"then" that mean the request asks for more than a search.
const MORE_WORK: &[&str] = &[
    "open",
    "click",
    "go",
    "send",
    "play",
    "buy",
    "download",
    "reply",
    "summarize",
    "summarise",
    "tell",
    "read",
    "scroll",
    "type",
    "copy",
    "save",
    "write",
    "show",
    "press",
    "then",
    "email",
];

/// `text` without `prefix` when it starts with it as whole words.
fn strip_words<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    let rest = &text[prefix.len()..];
    (head.eq_ignore_ascii_case(prefix) && (rest.is_empty() || rest.starts_with([' ', ','])))
        .then(|| rest.trim_start_matches([' ', ',']))
}

fn clean(prompt: &str) -> Option<String> {
    let text = prompt.trim();
    if text.is_empty() || text.len() > 400 || text.contains(['\n', '\r', '\t']) {
        return None;
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = text.trim_end_matches(['.', '!', '?', ',', ' ']);
    while let Some(next) = POLITE.iter().find_map(|p| strip_words(rest, p)) {
        rest = next;
    }
    while let Some(head) = [" please", " for me", " now"].iter().find_map(|s| {
        let at = rest.len().checked_sub(s.len())?;
        rest.get(at..)?.eq_ignore_ascii_case(s).then(|| &rest[..at])
    }) {
        rest = head.trim_end_matches(',');
    }
    Some(rest.to_string())
}

/// Understand a request that only asks to open websites or apps, or to search
/// the web. `None`: not (only) that, so Freefall should get it.
pub fn plan(prompt: &str) -> Option<LaunchPlan> {
    let text = clean(prompt)?;
    let apps = std::cell::OnceCell::new();
    plan_with(&text, &|| apps.get_or_init(installed_apps).clone())
}

fn plan_with(text: &str, apps: &dyn Fn() -> Vec<DesktopApp>) -> Option<LaunchPlan> {
    if let Some(plan) = plan_search(text) {
        return Some(plan);
    }
    let rest = OPEN_VERBS.iter().find_map(|v| strip_words(text, v))?;
    plan_open(rest, apps)
}

fn plan_search(text: &str) -> Option<LaunchPlan> {
    let mut browser = None;
    let mut rest = text;
    // "open the browser and search for ..."
    if let Some(after) = OPEN_VERBS.iter().find_map(|v| strip_words(text, v)) {
        let lower = after.to_ascii_lowercase();
        let at = lower
            .find(" and search ")
            .or_else(|| lower.find(" and google "))?;
        let mut name = &lower[..at];
        for word in ["my ", "the ", "a "] {
            name = name.strip_prefix(word).unwrap_or(name);
        }
        if !matches!(name, "browser" | "web browser" | "google") {
            browser = Some(Browser::parse(name)?);
        }
        rest = &after[at + " and ".len()..];
    }
    let mut query = [
        "search the web for",
        "search google for",
        "search online for",
        "search for",
        "google",
    ]
    .iter()
    .find_map(|p| strip_words(rest, p))?;
    // "... in chrome"
    let lower = query.to_ascii_lowercase();
    for (at, word) in [" in my ", " on my ", " in ", " on ", " using "]
        .iter()
        .filter_map(|w| lower.rfind(w).map(|at| (at, w)))
    {
        if let Some(found) = Browser::parse(&lower[at + word.len()..]) {
            browser = Some(found);
            query = &query[..at];
            break;
        }
    }
    let query = query.trim_matches(['"', '“', '”', ' ']);
    let words: Vec<String> = query.split(' ').map(str::to_ascii_lowercase).collect();
    let more = words.windows(2).any(|w| {
        matches!(w[0].trim_end_matches(','), "and" | "then") && MORE_WORK.contains(&w[1].as_str())
    });
    if query.is_empty() || more || (words.len() == 1 && words[0] == "it") {
        return None;
    }
    let mut url = reqwest::Url::parse("https://www.google.com/search").ok()?;
    url.query_pairs_mut().append_pair("q", query);
    Some(LaunchPlan {
        targets: vec![Target::Web {
            label: format!("Google search for “{query}”"),
            url: url.to_string(),
        }],
        browser,
        new_window: false,
    })
}

fn plan_open(rest: &str, apps: &dyn Fn() -> Vec<DesktopApp>) -> Option<LaunchPlan> {
    let words: Vec<&str> = rest
        .split([' ', ','])
        .map(|w| {
            w.trim_matches(['"', '“', '”', '\'', ';'])
                .trim_end_matches(['.', ':', '!', '?'])
        })
        .filter(|w| !w.is_empty())
        .collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
    let on_web = lower.iter().any(|w| {
        matches!(
            w.as_str(),
            "tab" | "tabs" | "website" | "websites" | "site" | "sites" | "page" | "pages" | "web"
        )
    });

    let mut targets: Vec<Target> = Vec::new();
    let mut browser = None;
    let mut new_window = false;
    let mut i = 0;
    'words: while i < words.len() {
        // The browser to use: "in my google chrome".
        for n in [2, 1] {
            if let Some(found) = lower
                .get(i..i + n)
                .and_then(|w| Browser::parse(&w.join(" ")))
            {
                let before = lower[..i]
                    .iter()
                    .rev()
                    .find(|w| !matches!(w.as_str(), "my" | "the" | "a" | "new"));
                let place = before.is_some_and(|w| {
                    matches!(w.as_str(), "in" | "on" | "using" | "with" | "via" | "into")
                });
                if place {
                    if browser.is_some_and(|b| b != found) {
                        return None;
                    }
                    browser = Some(found);
                } else {
                    targets.push(Target::Browser(found));
                }
                i += n;
                if lower.get(i).is_some_and(|w| w == "browser") {
                    i += 1;
                }
                continue 'words;
            }
        }
        // Longest name first, so "google drive" is not "google".
        for n in (1..=4.min(words.len() - i)).rev() {
            let name = lower[i..i + n].join(" ");
            let site = SITES.iter().find(|(alias, ..)| *alias == name);
            let app = if (on_web && site.is_some()) || (n == 1 && FILLER.contains(&name.as_str())) {
                None
            } else {
                find_app(&name, &apps())
            };
            let target = match (app, site) {
                (Some(app), _) => Target::App(app),
                (None, Some((_, label, url))) => Target::Web {
                    label: (*label).into(),
                    url: (*url).into(),
                },
                (None, None) if n == 1 => match web_address(words[i]) {
                    Some(url) => Target::Web {
                        label: words[i].into(),
                        url,
                    },
                    None => continue,
                },
                _ => continue,
            };
            targets.push(target);
            i += n;
            continue 'words;
        }
        match lower[i].as_str() {
            "browser" => {
                targets.push(Target::DefaultBrowser);
            }
            "window" if i > 0 && lower[i - 1] == "new" => new_window = true,
            w if FILLER.contains(&w) => {}
            _ => return None, // something else is asked for: Freefall's job
        }
        i += 1;
    }

    // "open chrome and gmail", "open gmail in the browser": the browser is the place.
    if targets.iter().any(|t| matches!(t, Target::Web { .. })) {
        for target in &targets {
            if let Target::Browser(b) = target {
                if browser.is_some_and(|x| x != *b) {
                    return None;
                }
                browser = Some(*b);
            }
        }
        targets.retain(|t| !matches!(t, Target::Browser(_) | Target::DefaultBrowser));
    }
    let mut unique: Vec<Target> = Vec::new();
    for target in targets {
        if !unique.contains(&target) {
            unique.push(target);
        }
    }
    (!unique.is_empty() && unique.len() <= MAX_TARGETS).then_some(LaunchPlan {
        targets: unique,
        browser,
        new_window,
    })
}

/// A full http(s) address, or a bare domain with a well-known ending.
fn web_address(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    let full = if lower.starts_with("http://") || lower.starts_with("https://") {
        word.to_string()
    } else {
        let host = lower.split(['/', '?', '#']).next()?;
        let (name, port) = host.split_once(':').unwrap_or((host, ""));
        if !port.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if name == "localhost" {
            format!("http://{word}")
        } else {
            let (front, ending) = name.rsplit_once('.')?;
            let label_ok = |l: &str| {
                !l.is_empty()
                    && !l.starts_with('-')
                    && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            };
            if !WEB_ENDINGS.contains(&ending) || !front.split('.').all(label_ok) {
                return None;
            }
            format!("https://{word}")
        }
    };
    let url = reqwest::Url::parse(&full).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn app_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![xdg_data_home()];
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(std::env::split_paths(&system));
    dirs.push("/var/lib/flatpak/exports/share".into());
    dirs.push(home_dir().join(".local/share/flatpak/exports/share"));
    dirs.push("/var/lib/snapd/desktop".into());
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let dir = dir.join("applications");
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

fn installed_apps() -> Vec<DesktopApp> {
    let mut apps: Vec<DesktopApp> = Vec::new();
    for dir in app_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            // An earlier folder overrides later ones.
            if apps.iter().any(|a| a.id == id) {
                continue;
            }
            if let Some(app) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| parse_desktop_entry(id, &path, &text))
            {
                apps.push(app);
            }
        }
    }
    apps
}

fn parse_desktop_entry(id: &str, path: &Path, text: &str) -> Option<DesktopApp> {
    let mut app = DesktopApp {
        id: id.into(),
        name: String::new(),
        path: path.into(),
        exec: String::new(),
        terminal: false,
    };
    let mut inside = false;
    let mut is_app = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| inside) else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Type" => is_app = value == "Application",
            "Name" => app.name = value.into(),
            "Exec" => app.exec = value.into(),
            "Terminal" => app.terminal = value == "true",
            "NoDisplay" | "Hidden" if value == "true" => return None,
            _ => {}
        }
    }
    (is_app && !app.name.is_empty() && !app.exec.is_empty()).then_some(app)
}

fn find_app(name: &str, apps: &[DesktopApp]) -> Option<DesktopApp> {
    let programs: &[&str] = match name {
        "terminal" => &[
            "ptyxis",
            "gnome-terminal",
            "kgx",
            "konsole",
            "xfce4-terminal",
        ],
        "files" | "file manager" => &["nautilus", "dolphin", "thunar", "nemo"],
        "vs code" | "vscode" | "code" => &["code"],
        "text editor" => &["gnome-text-editor", "gedit", "kate", "mousepad"],
        "calculator" => &["gnome-calculator", "kcalc"],
        "settings" => &["gnome-control-center", "systemsettings"],
        _ => &[],
    };
    let program = |app: &DesktopApp| {
        let first = split_exec(&app.exec).ok()?.into_iter().next()?;
        Path::new(&first)
            .file_name()?
            .to_str()
            .map(str::to_ascii_lowercase)
    };
    apps.iter()
        .find(|a| a.name.to_lowercase() == name)
        .or_else(|| {
            apps.iter().find(|a| {
                a.id.rsplit('.')
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
        })
        .or_else(|| {
            programs
                .iter()
                .find_map(|p| apps.iter().find(|a| program(a).as_deref() == Some(*p)))
        })
        .cloned()
}

/// Split a desktop entry's Exec line into arguments, without its field codes.
fn split_exec(exec: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted => current.push(chars.next().unwrap_or('\\')),
            '%' => {
                if chars.next() == Some('%') {
                    current.push('%');
                    started = true;
                }
            }
            ' ' if !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                }
                started = false;
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if quoted {
        bail!("unclosed quote in the app's launch command");
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

/// Start a program that outlives this app. An early non-zero exit is an error;
/// one that is still running after `wait` has started.
fn start(program: &Path, args: &[String], wait: Duration) -> Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and allowed between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => bail!("{} failed ({status})", program.display()),
            None if Instant::now() >= deadline => {
                // Collect it when it ends, so it never stays as a zombie.
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            None => std::thread::sleep(Duration::from_millis(30)),
        }
    }
}

fn open_default(url: &str) -> Result<()> {
    let opener = which("xdg-open")
        .ok_or_else(|| anyhow!("xdg-open was not found, so the default browser is unknown"))?;
    start(&opener, &[url.to_string()], Duration::from_secs(3))
}

fn open_browser(browser: Browser, new_window: bool, urls: Vec<String>) -> Result<()> {
    let binary = browser
        .binary()
        .ok_or_else(|| anyhow!("{} is not installed", browser.label()))?;
    let mut args = Vec::new();
    if new_window {
        args.push("--new-window".to_string());
    }
    // Several addresses in one command open as tabs of the same window.
    args.extend(urls);
    start(&binary, &args, Duration::from_secs(2))
}

fn open_app(app: &DesktopApp) -> Result<()> {
    let wait = Duration::from_secs(2);
    if let Some(gtk) = which("gtk-launch") {
        return start(&gtk, &[app.id.clone()], wait);
    }
    if app.terminal {
        bail!("{} runs in a terminal; start it from there", app.name);
    }
    let mut args = split_exec(&app.exec)?;
    if args.is_empty() {
        bail!("{} has no launch command", app.name);
    }
    let program = args.remove(0);
    let program = which(&program).ok_or_else(|| anyhow!("{program} was not found"))?;
    start(&program, &args, wait)
}

/// A folder shown in the file manager (the logs folder).
pub fn open_folder(path: &Path) -> Result<()> {
    open_default(&path.to_string_lossy())
}

/// Open everything in a confirmed plan. Returns what was opened, or an error
/// that also names what did open.
pub fn open(plan: &LaunchPlan) -> Result<String> {
    let mut opened: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut note = |label: String, result: Result<()>| match result {
        Ok(()) => opened.push(label),
        Err(err) => failed.push(format!("{label}: {err:#}")),
    };
    let web: Vec<&Target> = plan
        .targets
        .iter()
        .filter(|t| matches!(t, Target::Web { .. }))
        .collect();
    match plan.browser {
        Some(browser) if !web.is_empty() => {
            let only_web = LaunchPlan {
                targets: web.iter().map(|t| (*t).clone()).collect(),
                ..plan.clone()
            };
            let urls = web.iter().map(|t| t.detail()).collect();
            note(
                only_web.names(),
                open_browser(browser, plan.new_window, urls),
            );
        }
        _ => {
            for target in &web {
                note(target.label().into(), open_default(&target.detail()));
            }
        }
    }
    for target in &plan.targets {
        let result = match target {
            Target::Web { .. } => continue,
            Target::App(app) => open_app(app),
            Target::Browser(b) => open_browser(*b, plan.new_window, Vec::new()),
            Target::DefaultBrowser => open_default("https://www.google.com/"),
        };
        note(target.label().into(), result);
    }
    let place = plan.place();
    let done = format!("Opened {}", opened.join(" and "));
    let done = if place.is_empty() {
        done
    } else {
        format!("{done} {place}")
    };
    if failed.is_empty() {
        Ok(format!("{done}."))
    } else if opened.is_empty() {
        bail!("Could not open {}", failed.join("; "))
    } else {
        bail!("{done}, but could not open {}", failed.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, exec: &str) -> DesktopApp {
        DesktopApp {
            id: id.into(),
            name: name.into(),
            path: format!("/apps/{id}.desktop").into(),
            exec: exec.into(),
            terminal: false,
        }
    }

    fn parse(text: &str) -> Option<LaunchPlan> {
        let apps = vec![
            app("org.gnome.Calculator", "Calculator", "gnome-calculator"),
            app("org.gnome.Ptyxis", "Ptyxis", "ptyxis --new-window"),
            app("code", "Visual Studio Code", "/usr/share/code/code %F"),
            app("spotify", "Spotify", "spotify %U"),
        ];
        plan_with(&clean(text)?, &|| apps.clone())
    }

    fn urls(text: &str) -> Vec<String> {
        parse(text)
            .unwrap_or_else(|| panic!("not understood: {text}"))
            .targets
            .iter()
            .map(Target::detail)
            .collect()
    }

    const GMAIL: &str = "https://mail.google.com/";
    const LINKEDIN: &str = "https://www.linkedin.com/";

    #[test]
    fn the_reported_request_opens_two_pages_in_chrome() {
        let plan = parse("open linkedin gmail in my chrome in 2 new tabs").unwrap();
        assert_eq!(plan.browser, Some(Browser::Chrome));
        assert_eq!(plan.names(), "LinkedIn and Gmail");
        assert_eq!(
            urls("open linkedin gmail in my chrome in 2 new tabs"),
            [LINKEDIN, GMAIL]
        );
    }

    #[test]
    fn spoken_and_typed_variants() {
        for text in [
            "Open LinkedIn and Gmail in two new tabs.",
            "Please open Linked In, Gmail in Google Chrome",
            "Hey Ann, can you open linkedin and open gmail for me?",
            "open chrome and linkedin and gmail",
            "open LinkedIn and Gmail in a new window using firefox",
        ] {
            assert_eq!(urls(text), [LINKEDIN, GMAIL], "{text}");
        }
        assert!(parse("open gmail in a new window").unwrap().new_window);
        assert_eq!(
            urls("go to Example.com/A?b=C"),
            ["https://example.com/A?b=C"]
        );
        assert_eq!(urls("open localhost:3000"), ["http://localhost:3000/"]);
        assert_eq!(urls("open google drive"), ["https://drive.google.com/"]);
    }

    #[test]
    fn searches_are_encoded() {
        assert_eq!(
            urls("Open the browser and search for today's weather"),
            ["https://www.google.com/search?q=today%27s+weather"]
        );
        assert_eq!(
            urls("search for a&b #1 --help in chrome"),
            ["https://www.google.com/search?q=a%26b+%231+--help"]
        );
        assert_eq!(
            urls("google salt and pepper"),
            ["https://www.google.com/search?q=salt+and+pepper"]
        );
    }

    #[test]
    fn apps_and_browsers() {
        let name = |t: &str| parse(t).unwrap().names();
        assert_eq!(name("open calculator"), "Calculator");
        assert_eq!(name("launch the terminal"), "Ptyxis");
        assert_eq!(name("open visual studio code"), "Visual Studio Code");
        assert_eq!(name("open vs code"), "Visual Studio Code");
        assert_eq!(
            parse("open google chrome").unwrap().targets,
            [Target::Browser(Browser::Chrome)]
        );
        assert_eq!(
            parse("open my browser").unwrap().targets,
            [Target::DefaultBrowser]
        );
        // The installed app, unless a tab or website is asked for.
        assert!(matches!(
            parse("open spotify").unwrap().targets[0],
            Target::App(_)
        ));
        assert_eq!(
            urls("open spotify in a new tab"),
            ["https://open.spotify.com/"]
        );
    }

    #[test]
    fn anything_else_goes_to_freefall() {
        for text in [
            "open gmail and reply to Ana",
            "open gmail in incognito",
            "don't open gmail",
            "what can you do for me",
            "open notes.md",
            "open the settings and turn on dark mode",
            "start recording",
            "open 2 new tabs",
            "open javascript:alert(1)",
            "open file:///etc/passwd",
            "open https://user:pw@example.com/",
            "open -version",
            "search for shoes and buy the first one",
            "open gmail in chrome and linkedin in firefox",
            "Summarize what is on my screen",
            "",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn desktop_entries() {
        let text = "[Desktop Entry]\nType=Application\nName=Demo App\nExec=\"/opt/my demo/run\" --x=100%% %U\n[Desktop Action a]\nName=Other\nExec=other\n";
        let app = parse_desktop_entry("demo", Path::new("/a/demo.desktop"), text).unwrap();
        assert_eq!(app.name, "Demo App");
        assert_eq!(
            split_exec(&app.exec).unwrap(),
            ["/opt/my demo/run", "--x=100%"]
        );
        assert!(parse_desktop_entry(
            "d",
            Path::new("/d"),
            &format!("{text}").replace("Type=Application", "Type=Application\nNoDisplay=true")
        )
        .is_none());
        assert!(split_exec("\"open").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_program_is_reported() {
        assert!(start(Path::new("/bin/false"), &[], Duration::from_secs(2)).is_err());
        assert!(start(Path::new("/bin/true"), &[], Duration::from_secs(2)).is_ok());
        let begin = Instant::now();
        assert!(start(
            Path::new("/bin/sleep"),
            &["3".into()],
            Duration::from_millis(200)
        )
        .is_ok());
        assert!(begin.elapsed() < Duration::from_secs(2));
    }
}
