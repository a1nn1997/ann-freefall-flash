# Ann Voice Agent

**A vendor-neutral, voice-first desktop agent with a native Linux UI, Rust CLI, pluggable desktop runtime and local OpenAI-compatible model gateway.**

Ann Voice Agent lets you speak or type a request, transcribes speech on-device, and runs the request through the model provider and desktop runtime you choose. It works with any OpenAI-compatible endpoint: hosted providers, self-hosted gateways, OpenRouter, Groq, Together, DeepSeek, Sarvam AI, OpenCode, Ollama, llama.cpp or vLLM.

The repository URL and executable names (`flashfreefall`, `freefall-ui`) are kept for continuity with earlier releases; the product is presented and configured as **Ann Voice Agent**.

## What it does

- **Talk or type naturally**: the native desktop window and CLI share one engine, one config and one session history.
- **Bring any model**: use the `Custom provider` preset with any OpenAI-compatible `base_url`, `model` and optional API key, or pick one of the built-in convenience presets. Local Ollama is the offline default.
- **Universal loopback gateway**: the desktop runtime talks to a token-protected local `/v1/models` and `/v1/chat/completions` gateway. The gateway forwards requests to the configured upstream provider and streams results back in standard OpenAI chunks.
- **Bring any desktop runtime**: use the built-in Freefall adapter or configure the `command` backend with any executable that accepts the runtime contract below. No model vendor and no external agent CLI is required.
- **Local voice**: push-to-talk recording uses PipeWire and an on-device Whisper server. Audio never leaves the machine.
- **Safe desktop actions**: requests run in `dry-run`, `guide`, `background` or `drive` mode. Drive asks every time, is never saved, shows a stop control, and has time and step limits.
- **Direct requests without a model**: simple "open Gmail and LinkedIn" or "open calculator" commands are handled after confirmation and use zero model requests.
- **Inspectable**: diagnostics page, structured logs, session history, JSON export, token-protected gateway and explicit provider settings.

## Architecture

```
 freefall-ui (egui)        flashfreefall CLI
      │                         │
      └───────────┬─────────────┘
                  ▼
             shared Engine
             ├── Config and SessionStore (JSON)
             ├── Local Model Gateway (127.0.0.1, bearer token)
             │     ├── GET  /v1/models
             │     └── POST /v1/chat/completions
             │           ├── built-in presets
             │           └── Custom provider / any OpenAI-compatible endpoint
             ├── Voice pipeline (pw-record → local Whisper server)
             └── Desktop Runtime Adapter
                   ├── freefall: Freefall brain + Linux client
                   ├── command: any configured executable
                   └── modes: dry-run / guide / background / drive
```

The model gateway is independent of the desktop action backend. Hosted providers receive HTTP requests directly from the gateway; local Ollama presets can talk to Ollama directly. The gateway listens on loopback only and requires a per-run random bearer token known only to the runtime process.

## Desktop runtime backends

### `freefall` adapter (default)

Uses an installed Freefall-compatible runtime at `~/.local/opt/freefall/squashfs-root/AppRun` (or `runtime.apprun`). This adapter provides the familiar Freefall safety gate: confirmation prompts, dry-run default, Escape-twice stop shortcut and notifications for steps that need approval. Ann Voice Agent does not bundle or replace that runtime.

### `command` backend (any executable)

Run any local executable as the desktop runtime. Configure it in `~/.config/ann-voice-agent/config.json`:

```json
{
  "runtime": {
    "backend": "command",
    "command": "/absolute/path/to/your-runtime",
    "args": ["--mode", "agentic"]
  }
}
```

Or set `ANN_RUNTIME_BACKEND=command` and `ANN_RUNTIME_COMMAND=/absolute/path/to/your-runtime`.

Contract for the executable:

- **Arguments:** configured `runtime.args` followed by the task prompt as the final argument.
- **Environment variables:**
  - `ANN_RUNTIME_TASK`: the user request text
  - `ANN_RUNTIME_MODE`: `dry-run`, `guide`, `background` or `drive`
  - `ANN_RUNTIME_MODEL_ID`: selected preset id
  - `ANN_RUNTIME_PROVIDER_SPEC`: provider spec for the selected model
  - `ANN_RUNTIME_PROVIDER_URL`, `ANN_RUNTIME_PROVIDER_MODEL`: active provider endpoint and model
  - `ANN_RUNTIME_FAKE`: `1` when fake/simulated mode is enabled
  - `ANN_RUNTIME_TARGET`: optional target app for background mode
  - `ANN_RUNTIME_GATEWAY_URL`, `ANN_RUNTIME_GATEWAY_TOKEN`: local OpenAI-compatible gateway when the selected provider uses it
- **Output:** each stdout/stderr line streams to the activity log. The final `say: ...` line is the user-facing result; if none is present, the last non-empty stdout line is used. A non-zero exit code is reported as a failure with the last stderr line.
- **Limits:** cancelling or exceeding the task timeout terminates the process.

Safety for the `command` backend depends on the executable you choose: Ann Voice Agent enforces confirmation modes, the request timeout and cancellation, while the backend is responsible for any additional screen-action guards.

## Install and build

Requirements:

- Linux x86_64, Rust (edition 2021)
- X11/Wayland/OpenGL development packages for the native UI
- PipeWire and a local Whisper binary/model for voice input
- Any OpenAI-compatible provider, or local Ollama for an offline model
- A desktop runtime: the Freefall adapter or any executable implementing the command contract

```bash
cargo build                          # debug build with native UI
cargo test                           # unit + integration tests
cargo test --no-default-features     # headless CLI build tests
cargo run --bin flashfreefall        # interactive CLI
cargo run --bin freefall-ui          # desktop window
cargo run --bin flashfreefall -- doctor

./scripts/install.sh                 # release build + ~/.local install
./scripts/install.sh --no-ui         # headless CLI build
./scripts/install.sh --terminal      # launcher opens the CLI in a terminal
```

Installed files:

- `~/.local/bin/flashfreefall`: CLI
- `~/.local/bin/freefall-ui`: desktop window
- `~/.local/share/applications/ann-voice-agent.desktop`: app launcher
- `~/.local/share/icons/hicolor/512x512/apps/ann-voice-agent.png`: app icon

## Choose any model provider

### Option 1: any OpenAI-compatible endpoint (recommended)

Set the provider-neutral environment variables:

```bash
export ANN_BASE_URL="https://your-provider.example/v1"
export ANN_MODEL="your-model-id"
export ANN_API_KEY="your-api-key"        # optional for local endpoints
flashfreefall run "Open the calculator"
```

The same fields can be saved in config under `provider.base_url`, `provider.model`, `provider.api_key` and `provider.label`, or edited in **Settings → Model provider** in the desktop app. They are used by the `Custom provider` preset.

### Option 2: local Ollama (offline default)

The default preset is `qwen` on local Ollama:

```bash
export ANN_MODEL="qwen3.5:4b"
flashfreefall doctor
flashfreefall --fake run "Say hello and open the demo"
```

### Option 3: built-in hosted presets

The catalog also includes convenience presets for OpenCode Go, OpenCode, Sarvam AI and additional Ollama models. These are optional; credentials stay in environment variables:

- `OPENCODE_API_KEY` for OpenCode Go / OpenCode presets
- `SARVAM_API_KEY` for Sarvam AI presets

No external OpenCode CLI is required: hosted requests go straight from the local gateway to the provider's OpenAI-compatible API.

## Quick start

```bash
# Diagnostics: provider, gateway, runtime, Whisper, recorder
flashfreefall doctor

# Safe offline demo with the fixture screen
flashfreefall --fake --model qwen run "Say hello and open the demo"

# Interactive voice/text shell
flashfreefall

# Standalone push-to-talk loop
flashfreefall voice

# Desktop window
freefall-ui
```

In the UI:

1. Choose a model in the selector or **Models** page. Use **Custom provider** for your own endpoint.
2. Pick a mode: **Dry run**, **Guide**, **Background** (needs a target app) or choose Drive per request after confirmation.
3. Tap the microphone or press **Space** / **Ctrl+Space**, speak, then press again to stop. The transcript is sent automatically and the activity log streams live.
4. **Cancel** stops the in-progress request. Requests are saved in **History** and the sidebar sessions.
5. Enable **Fake demo mode** (or `--fake`) to exercise the full pipeline without real screen input.

## Desktop modes and safety

| Request | Behavior |
| --- | --- |
| Open websites or installed apps ("open GitHub", "open calculator") | Shows the exact list and opens it after confirmation. No model call and no screen sharing. |
| Anything else in **Dry run** or **Guide** | Plans or explains without changing the desktop. Dry run asks before making one request real (Drive). |
| Anything else in **Background** | Target-app mode; the Freefall adapter can press and fill labelled controls in one already-open app. |
| Anything else in **Drive** | Uses the real mouse and keyboard after permission for that request only. Never saved as default. Shows a Stop control and ends after 10 minutes or 30 model requests. |

The app's provider consent notice shows the actual provider label and endpoint before screen content or task text is sent to a provider. With the Freefall adapter, its safety gate remains in force: confirmation prompts, dry-run default, Escape-twice stop shortcut and approval notifications.

## CLI

```text
flashfreefall [--config PATH] [-m|--model NAME] [--mode dry-run|guide|background|drive]
              [--private APP] [--fake] [COMMAND]

Commands:
  repl (default)        interactive voice/text shell
  run [MESSAGE] [--text TEXT] [--json] [--yes]
  voice [--once] [--transcribe-only] [--check-audio WAV]
  models [--json]
  doctor [--json]
  sessions list|show <id>|delete <id>|clear|export <id> [-o FILE]|path
  config [show|path|set <key> <value>]
  ui
  install [--terminal] [--bin-dir DIR] [--desktop-dir DIR] [--icon-dir DIR]
  uninstall
```

Useful config commands:

```bash
flashfreefall config set provider.base_url https://your-provider.example/v1
flashfreefall config set provider.model your-model-id
flashfreefall config set model custom
flashfreefall config set runtime.command /absolute/path/to/runtime
flashfreefall config set runtime.args draft
flashfreefall config set runtime.backend command
flashfreefall config show
```

`--model` accepts a preset id or any custom model id when the custom provider is configured.

REPL commands include `/models`, `/model`, `/mode`, `/target`, `/fake`, `/status`, `/sessions`, `/session`, `/new`, `/history`, `/export`, `/doctor`, `/config`, `/install`, `/ui`, `/voice`, `/help` and `/quit`. Lines starting with `!` run a local shell command.

## Configuration

Canonical config path: `~/.config/ann-voice-agent/config.json` (override with `ANN_CONFIG`). Existing configs at `~/.config/freefall-ui/config.json` or `FREEFALL_UI_CONFIG` still load and stay in place.

Important keys:

| Key | Default | Meaning |
| --- | --- | --- |
| `model` | `qwen` | preset id (`custom`, `qwen`, `gemma`, `phi`, or any catalog preset) |
| `provider.label` | `Custom provider` | display label for the custom provider |
| `provider.base_url` | empty | OpenAI-compatible base URL for `custom` |
| `provider.model` | empty | model id sent to the custom provider |
| `provider.api_key` | `null` | optional API key (prefer `ANN_API_KEY` env) |
| `provider.timeout_secs` | `180` | upstream request timeout |
| `mode` | `dry-run` | `dry-run`, `guide` or `background` |
| `private_app` | `null` | target app for background mode |
| `fake` | `false` | simulated screen/backends demo mode |
| `task_timeout_secs` | `240` | per-task budget |
| `brain_port` | `8765` | preferred Freefall adapter brain port |
| `bridge_port` | `18770` | preferred local model gateway port |
| `runtime.backend` | `freefall` | `freefall` or `command` (legacy `freefall` JSON key accepted; `freefall.apprun` maps to `runtime.apprun`) |
| `runtime.command` | empty | executable for the `command` backend |
| `runtime.args` | `[]` | arguments placed before the prompt for the `command` backend |
| `runtime.apprun` | `~/.local/opt/freefall/squashfs-root/AppRun` | Freefall adapter entry point |
| `runtime.max_width` | `1280` | Freefall adapter screenshot width cap |
| `whisper.binary/model/url/language` | local paths | on-device speech configuration |
| `recorder` | `/usr/bin/pw-record` | microphone recorder |
| `ui.theme` | `dark` | `dark` or `light` |

Environment variables:

| Variable | Purpose |
| --- | --- |
| `ANN_BASE_URL`, `ANN_MODEL`, `ANN_API_KEY` | Canonical provider-neutral gateway configuration |
| `ANN_CONFIG`, `ANN_DATA_DIR` | Config and data locations |
| `ANN_MODE`, `ANN_PRIVATE_APP`, `ANN_FAKE` | Runtime selections |
| `ANN_RUNTIME_BACKEND`, `ANN_RUNTIME_COMMAND`, `ANN_RUNTIME_APPRUN` | Desktop runtime backend configuration (`command` selects the generic backend) |
| `ANN_WHISPER_BIN`, `ANN_WHISPER_MODEL`, `ANN_WHISPER_URL` | Whisper settings |
| `ANN_BRAIN_PORT`, `ANN_BRIDGE_PORT` | Loopback ports |
| `ANN_BIN_DIR`, `ANN_DESKTOP_DIR`, `ANN_ICON_DIR` | Installer destinations |
| `OPENCODE_API_KEY`, `SARVAM_API_KEY` | Optional credentials for hosted presets |
| `FREEFALL_UI_CONFIG`, `FREEFALL_UI_DATA_DIR`, `FREEFALL_UI_MODEL`, `FREEFALL_UI_MODE`, `FREEFALL_UI_PRIVATE`, `FREEFALL_UI_FAKE`, `FREEFALL_UI_APPRUN`, `FREEFALL_UI_WHISPER_BIN`, `FREEFALL_UI_WHISPER_MODEL`, `FREEFALL_UI_WHISPER_URL`, `FREEFALL_UI_BRAIN_PORT`, `FREEFALL_UI_BRIDGE_PORT`, `FREEFALL_UI_BIN_DIR`, `FREEFALL_UI_DESKTOP_DIR`, `FREEFALL_UI_ICON_DIR` | Legacy aliases accepted for existing installs |

Logs live in `<data_dir>/logs`: `app.log`, `brain.log`, `whisper.log` and `recorder.log`, rotated at about 1 MB.

## Privacy and security

- **Audio stays local**: recordings go to a temporary WAV and are transcribed by the local Whisper loopback server, then deleted.
- **Direct provider requests**: the local gateway forwards only the request messages, optional tools and options to the configured endpoint. It does not read your shell history, editor settings, skills or MCP configs.
- **Token-protected loopback**: the gateway binds `127.0.0.1` with a random per-run bearer token; unauthorized requests are rejected.
- **Explicit provider consent**: before screen content or task text is sent to a provider for a real task, the app shows the provider label and endpoint and asks once per provider.
- **Cancel stops work**: cancelling a task drops the in-flight gateway request and stops the running runtime process.
- **No forced vendor account**: local Ollama is the default, and custom OpenAI-compatible endpoints need no vendor-specific CLI or login.
- Installing Ann Voice Agent does not overwrite an existing `~/.local/bin/freefall` binary or its configuration.

## Project layout

```
src/
  cli.rs            CLI, REPL, voice loop, sessions/config/models/doctor
  ui.rs             native egui UI (hero, conversation, history, models, diagnostics, settings)
  engine.rs         desktop runtime orchestration, model gateway lifecycle, task runner
  bridge.rs         vendor-neutral local OpenAI-compatible model gateway
  model_presets.rs  optional provider presets + custom OpenAI-compatible provider
  config.rs         JSON config, runtime/provider settings, environment overrides
  diagnostics.rs    shared doctor checks
  voice.rs          pw-record capture, WAV validation, local Whisper server
  history.rs        persistent sessions/turns and Markdown/JSON export
  launcher.rs       confirmed website/app launcher
  applog.rs         rotating logs and redaction
  install.rs        Linux desktop installer/uninstaller
  main.rs           `flashfreefall` binary
  bin/freefall_ui.rs `freefall-ui` binary
tests/bridge_e2e.rs gateway forwarding, auth, streaming wrapper and concurrency tests
scripts/            install helper and icon generator
assets/             app icon
```

## Known limitations

- No screen-control engine is bundled. The default Freefall adapter requires a separately installed Freefall-compatible runtime; the `command` backend delegates screen actions to your chosen executable.
- The local gateway accepts streaming requests from the runtime and returns OpenAI-style chunks, but forwards each upstream request non-streaming. Token-by-token upstream streaming is not implemented.
- Anthropic and Gemini native request shapes are not implemented directly; use an OpenAI-compatible gateway in front of them.
- The built-in preset catalog is a convenience list. Any other model id works through the Custom provider and is forwarded unchanged.
- Desktop automation safety ultimately depends on the selected runtime backend and the user's desktop portal permissions.

## License

MIT. See [LICENSE](LICENSE).
