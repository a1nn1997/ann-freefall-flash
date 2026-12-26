# Ann Freefall-Flash

**Ann Freefall-Flash** is a voice-first desktop agent UI and full Rust CLI built on
[Freefall](https://github.com/walidboulanouar/freefall) and OpenCode/DeepSeek,
using the same architecture as **Ann Harness**:

- a native **egui/eframe desktop window** (`freefall-ui` / `flashfreefall ui`)
- a shared **Rust CLI** (`flashfreefall`) with a slash-command REPL, one-shot
  `run`, push-to-talk `voice`, sessions, models, doctor and config commands
- one persistent **JSON config** used by both CLI and UI
- selectable **model presets** shared with Harness:
  - **DeepSeek V4.1 Flash 1214 Fast** (`deepseek-flash-fast`)
  - **DeepSeek V4.1 Flash 1214** (`deepseek-flash`)
  - every model from `opencode models`: **OpenCode Go** (34), **OpenCode** (9),
    **Sarvam AI** (9), and local **Ollama** (`qwen`, `gemma`, `phi`, `qwen3:0.6b`)
- a locally managed **OpenCode bridge** (OpenAI-compatible Chat Completions on
  loopback) that routes every non-Ollama preset through the installed OpenCode CLI
- a locally managed **Freefall brain + Linux client** per task, on an isolated
  loopback port
- on-device **voice transcription** with the local Whisper server (same model
  and server used by Freefall Voice) and `pw-record` microphone capture
- persistent **sessions/history**, a Diagnostics (`doctor`) surface, and a
  Linux desktop launcher installer

It turns the original terminal-only `freefall-voice` workflow into a
Skydive-style experience: open the window, tap the mic (or press **Space**) and
speak once. The request is transcribed locally. Requests that only ask to open
websites or installed apps are carried out by this app after you confirm; the
rest goes to Freefall.

## Architecture

```
 freefall-ui (egui)        flashfreefall CLI
      │                         │
      └───────┬─────────────────┘
              ▼
        shared Engine
        ├── Config (~/.config/freefall-ui/config.json)
        ├── SessionStore (~/.local/share/freefall-ui/sessions.json)
        ├── OpenCode bridge  (127.0.0.1:<bridge_port>/v1, bearer token)
        │     └── opencode --standalone run --agent freefall-bridge
        │           --model opencode-go/deepseek-v4.1-flash[-fast]
        ├── Freefall brain   (AppRun brain --config <generated> --port <free>)
        │     └── provider = openai-compatible:opencode-go/<model>
        │         or      = ollama:<model>
        ├── Freefall Linux client (AppRun client --brain ws://... --text ...)
        └── Whisper server   (local, 127.0.0.1:<ephemeral>/v1)
              └── pw-record → WAV → POST /v1/audio/transcriptions
```

The engine lives in `src/engine.rs` and is shared by the CLI and UI. The UI
never talks to Freefall directly; every page and command goes through the same
persisted config, engine, model catalog and session store, so CLI edits and UI
edits stay in sync.

## What it can and cannot do

| Request | What happens |
| --- | --- |
| "open gmail and linkedin in chrome", "open github.com", "search for train times", "open calculator" | Shows the exact list, and opens it when you press **Open**. No model is used and no screen is shared. Works in every mode except fake demo. |
| Anything else, **Dry run** or **Guide** | Freefall plans or explains the steps. Nothing changes; the result says *Simulated - nothing was changed*. In Dry run, a request for something to be done first asks whether to do it for real, which is Drive for that one request. |
| Anything else, **Background** | Freefall can press and fill labelled controls in one app that is already open. |
| Anything else, **Drive** | Freefall uses your real mouse and keyboard, in any window, after you allow that one request. |

**Drive** asks every time, is never saved as the default mode, and shows a small
red window with **Stop** while it runs. The stop shortcut works too: Esc twice on
X11, Ctrl+Super+Esc on Wayland (your desktop asks you to confirm it). Every stop lets
go of held keys and mouse buttons. A run ends after 10 minutes or 30 model
requests, and a notification says how it went. Freefall presses Enter and Space
by itself when its check rates the step low risk; for other steps the check wants
confirmed, a notification asks: **Allow**, **Allow all clicks** or **Stop**. On GNOME, switch on **Allow Remote Interaction** in the
desktop's dialog. It needs a Freefall client with `--ask`, and is tested
on X11 and on a headless GNOME 50 (Wayland), with a simulated model.

## Requirements

- Linux x86_64, Rust (edition 2021)
- Freefall AppImage extracted under `~/.local/opt/freefall/squashfs-root`
  (override with `freefall.apprun` or `FREEFALL_UI_APPRUN`)
- OpenCode CLI (`~/.opencode/bin/opencode` or on `PATH`) signed in with
  `opencode auth login` for the DeepSeek presets
- Local Whisper server binary + model for voice (defaults match the
  OpenWhispr/Freefall Voice installation; override in config/Settings)
- `pw-record` (PipeWire) for microphone capture
- For the desktop UI: X11/Wayland/OpenGL development packages (same as Harness)

## Build, run and install

```bash
cargo build                         # debug build with the desktop UI
cargo test                          # unit tests
cargo run --bin flashfreefall       # interactive CLI (default = REPL)
cargo run --bin freefall-ui         # desktop app window
cargo run --bin flashfreefall -- ui # same desktop app from the CLI binary
cargo run --bin flashfreefall -- doctor

# release + install launcher into ~/.local (does not touch the original `freefall` binary)
./scripts/install.sh
./scripts/install.sh --no-ui        # headless CLI build
./scripts/install.sh --terminal     # launcher opens the CLI in a terminal
```

Installed files:

- `~/.local/bin/flashfreefall` — CLI
- `~/.local/bin/freefall-ui` — desktop window
- `~/.local/share/applications/ann-freefall-flash.desktop` — **Ann Freefall-Flash**
  launcher
- `~/.local/share/icons/hicolor/512x512/apps/ann-freefall-flash.png`

## Quick start

```bash
# Check everything first
flashfreefall doctor

# Safe offline demo: fake Freefall screen, local task, DeepSeek through OpenCode
flashfreefall --fake --model deepseek-flash run "Say hello and open the demo"

# Interactive voice shell: press Enter to record, Enter again to stop
flashfreefall

# Standalone push-to-talk loop
flashfreefall voice

# Desktop window (Skydive-style mic button + model/mode selectors)
freefall-ui
```

In the UI:

1. Pick **DeepSeek V4.1 Flash 1214 Fast** or **DeepSeek V4.1 Flash 1214** (or a
   local Ollama preset) in the selector or on the **Models** page.
2. Pick a Freefall mode: **Dry run**, **Guide**, or **Background** (background
   needs a target app name in the composer field).
3. Tap the microphone or press **Space / Ctrl+Space**, speak, and press again
   to stop. The transcript is sent automatically and the action log streams
   live into the conversation.
4. **Cancel** stops the running Freefall client. Every request is stored in
   **History** and in the sidebar sessions.

Enable **Fake demo mode** in Settings (or `--fake` / `/fake on`) to try the
entire pipeline with Freefall's fixture screen and no real input.

For screenshots and QA, `FREEFALL_UI_PREVIEW` accepts comma-separated states
such as `hero`, `history`, `models`, `diagnostics`, `settings`, `light` or
`dark`, matching the Harness `HARNESS_UI_PREVIEW` workflow.

## CLI

```text
flashfreefall [--config PATH] [-m|--model NAME] [--mode dry-run|guide|background|drive]
              [--private APP] [--fake] [COMMAND]

Commands:
  repl (default)        interactive voice/text shell
  run [MESSAGE] [--text TEXT] [--json] [--yes]
                        --yes opens requested websites and apps without asking
  voice [--once] [--transcribe-only] [--check-audio WAV]
  models [--json]
  doctor [--json]
  sessions list|show <id>|delete <id>|clear|export <id> [-o FILE]|path
  config [show|path|set <key> <value>]
  ui
  install [--terminal] [--bin-dir DIR] [--desktop-dir DIR] [--icon-dir DIR]
  uninstall
```

REPL commands:

```text
<empty line>                  push-to-talk: record, stop, transcribe, run
<text>                        typed request through Freefall
!<shell command>              run a local shell command
/check-audio <wav>            transcribe a WAV only

/models                       list model presets
/model [name]                 show or switch model (saved)
/mode [dry-run|guide|background|drive]
/target [app|off]             target app for background mode
/fake [on|off]                fake screen/backends demo mode
/status                       model, bridge, brain, whisper, session paths
/sessions, /session <prefix>  list or resume sessions
/new                          new session
/history, /export [file]      show/export active session

/doctor                       diagnostics
/config [show|set k v]        inspect/update config
/install, /ui, /voice         install launcher, open UI, standalone voice
/help, /quit
```

Model aliases include `deepseek-flash-fast`, `flash-fast`,
`deepseek-flash`, `flash`, `opencode`, `opencode-fast`, bare model ids,
`qwen`, `gemma`, `phi`, `deepseek-v1-flash*`, and provider/model ids such as
`opencode-go/gpt-6-luna`, `opencode/big-pickle` and `sarvam/gemma4`.

## Configuration

`~/.config/freefall-ui/config.json` (or `FREEFALL_UI_CONFIG`). Important keys:

| Key | Default | Meaning |
| --- | --- | --- |
| `model` | `deepseek-flash` | selected preset id |
| `mode` | `dry-run` | `dry-run`, `guide` or `background` |
| `private_app` | `null` | target app for background mode |
| `fake` | `false` | use Freefall fake screen/backends |
| `task_timeout_secs` | `240` | per-task budget passed to the client |
| `brain_port` | `8765` | preferred first loopback port for the managed brain |
| `bridge_port` | `18770` | preferred OpenCode bridge port (falls back if busy) |
| `whisper.binary/model/url/language` | local Whisper paths | voice configuration |
| `recorder` | `/usr/bin/pw-record` | microphone recorder |
| `freefall.apprun` | `~/.local/opt/freefall/squashfs-root/AppRun` | Freefall runtime |
| `opencode.bin` | auto-discovered | OpenCode CLI path |
| `ui.theme` | `dark` | `dark` or `light` |

Environment overrides: `FREEFALL_UI_CONFIG`, `FREEFALL_UI_MODEL`,
`FREEFALL_UI_MODE`, `FREEFALL_UI_PRIVATE`, `FREEFALL_UI_FAKE`,
`FREEFALL_UI_DATA_DIR`, `FREEFALL_UI_APPRUN`, `FREEFALL_UI_WHISPER_BIN`,
`FREEFALL_UI_WHISPER_MODEL`, `FREEFALL_UI_WHISPER_URL`, `OPENCODE_BIN`,
`FREEFALL_UI_BRAIN_PORT`, `FREEFALL_UI_BRIDGE_PORT`.

Logs are in `<data_dir>/logs`: `app.log` (errors and finished requests, without
their text), `brain.log`, `whisper.log` and `recorder.log`. Each is kept across
starts and moved to `<name>.1` at about 1 MB. The Diagnostics page shows the
newest app log lines and opens the folder.

The generated Freefall TOML (`<data_dir>/freefall.toml`) is isolated from the
user's `~/.config/freefall/config.toml`: the app writes it fresh for the model
being used and points Freefall at its own loopback bridge or Ollama.

## How the model connection works

The installed Freefall brain accepts any `vendor:model` OpenAI-compatible
endpoint. For the DeepSeek presets, Ann Freefall-Flash starts an in-process Rust
HTTP bridge on loopback with a per-run bearer token. Each Chat Completions
request (including screen frames as embedded images) is translated into an
`opencode --standalone run --agent freefall-bridge --model
opencode-go/<model>` call with restrictions that deny tools/actions. Both
`deepseek-v4.1-flash-fast` and `deepseek-v4.1-flash` are supported, so the
model picker changes the actual planner used on the next task.

For local presets, the generated Freefall config uses `ollama:<model>` at
`http://127.0.0.1:11434/v1`; the bridge is not involved.

## Safety and privacy

- Voice audio stays on the device: recording goes to a temporary WAV and is
  sent only to the local Whisper loopback server.
- Each planning step is one model request. OpenCode's extra "name this session"
  request is off, and your global `AGENTS.md`, `CLAUDE.md`, skills and MCP
  servers are not sent. **Cancel** also stops the request in progress. The
  action log and `app.log` show how many requests a task used.
- The OpenCode bridge listens on loopback only and requires a random bearer
  token known only to the managed brain.
- Freefall's own safety gate, dry-run default, confirmations and Esc-twice stop
  remain in force.
- The original `~/.local/bin/freefall` binary and Freefall configuration are
  not overwritten by `flashfreefall install`.

## Project layout

```
src/
  cli.rs            clap CLI, REPL, voice loop, sessions/config/models/doctor
  ui.rs             egui desktop UI (hero, conversation, history, models, diagnostics, settings)
  engine.rs         managed bridge + Freefall brain + client task runner + Whisper
  launcher.rs       opens websites and installed apps after confirmation
  applog.rs         app.log and helper logs
  bridge.rs         local OpenAI-compatible bridge to the OpenCode CLI
  voice.rs          pw-record, WAV validation, local Whisper server + transcription
  model_presets.rs  selectable DeepSeek/OpenCode and Ollama presets
  config.rs         persistent JSON config and environment overrides
  history.rs        persistent sessions/turns and Markdown export
  diagnostics.rs    doctor checks shared by CLI and UI
  install.rs        Linux desktop installer/uninstaller
  main.rs           `flashfreefall` binary
  bin/freefall_ui.rs `freefall-ui` binary
assets/ann-freefall-flash.png
scripts/generate_icon.py
scripts/install.sh
```
