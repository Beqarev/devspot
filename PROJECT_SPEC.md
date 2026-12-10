# devspot — macOS Developer Spotlight Launcher

## Vision
A fast, lightweight, keyboard-driven floating command launcher for macOS written in Rust. Triggered globally via hotkey (`Option + Space`), it stays hidden in the background/menu bar and pops up over active windows to execute developer workflows in milliseconds.

## Core Architecture & Tech Stack
- **Language:** Rust (edition 2021+)
- **UI & Windowing:** `eframe` / `egui` (borderless, floating, always-on-top spotlight bar, auto-focus input, `Esc` to hide, `Up/Down` to navigate results, `Enter` to execute)
- **Global Hotkey:** `global-hotkey` (`Option + Space` toggle show/hide)
- **Fuzzy Matching:** `nucleo-matcher` (fast Helix-grade fuzzy filtering)
- **Async Runtime:** `tokio` (all shell commands, port scans, and file scans run off the UI thread)
- **Clipboard:** `arboard` (instant copy of generated/converted values)
- **Error Handling:** `anyhow` / `thiserror` (zero `.unwrap()` / `.expect()` in production code)

## Plugin Architecture
Every feature is an isolated module implementing a shared `LauncherPlugin` trait:
- `id(&self) -> &'static str`
- `prefix(&self) -> Option<&'static str>` (e.g., `port`, `repo`, `uuid`, `epoch`, `b64`)
- `query(&self, input: &str) -> Vec<ActionItem>`
- `execute(&self, item: &ActionItem) -> anyhow::Result<ExecutionOutcome>` (CopyToClipboard, RunCommand, HideWindow, Refresh)

## MVP Plugins (Phase 1)
1. **Dev Utilities (`uuid`, `epoch`, `b64`):**
   - `uuid` -> Generates a fresh UUIDv4; `Enter` copies to clipboard and hides window.
   - `epoch <timestamp>` or `epoch now` -> Converts Unix seconds/milliseconds to human-readable UTC & local ISO-8601 strings (or shows current epoch); `Enter` copies.
   - `b64 <text>` / `b64d <base64>` -> Encodes/decodes Base64 strings; `Enter` copies.
2. **TCP Port Killer (`port [number]`):**
   - Scans active listening TCP ports on macOS (`lsof -iTCP -sTCP:LISTEN -n -P`), displays process name, PID, and port, and kills the selected PID (`kill -9 <pid>`) on `Enter`.
3. **Local Git Repo Opener (`repo <query>`):**
   - Scans configurable workspace directories (e.g., `~/Projects`, `~/Developer`, `~/RiderProjects`) for `.git` folders, fuzzy-matches repo names, and opens the selected repo in Rider, Cursor, or Terminal.

## Future Plugins (Phase 2)
- Clipboard history manager (`clip`)
- Docker container quick-controller (`docker`)
