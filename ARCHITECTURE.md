# `devspot` Architecture

## Overview
`devspot` is a fast, keyboard-driven floating developer spotlight launcher for macOS written in Rust (`edition = "2024"`). It runs an `eframe` / `egui` borderless always-on-top window on the main thread, toggles visibility via a global `Option + Space` hotkey, and executes all plugin queries, shell commands, and process operations off the UI thread on a `tokio` multi-threaded runtime.

## Crate Dependencies (`Cargo.toml`)
- `eframe = "0.38.0"` & `egui = "0.38.0"` — Borderless, floating, always-on-top spotlight UI (`App::logic`, `App::ui`, `App::clear_color`).
- `global-hotkey = "0.11.0"` — Global `Option + Space` (`Modifiers::ALT` + `Code::Space`) shortcut registration on macOS.
- `nucleo-matcher = "0.3.1"` — Helix-grade fuzzy matching and score ranking.
- `tokio = { version = "1.54.1", features = ["rt-multi-thread", "process", "sync", "time", "macros"] }` — Background async runtime for plugin queries and subprocess execution.
- `arboard = "3.7.0"` — Cross-platform clipboard integration.
- `anyhow = "1.0.105"` & `thiserror = "2.0.21"` — Structured error handling without `.unwrap()` or `.expect()` in production code.
- `async-trait = "0.1.92"` — Async methods on `LauncherPlugin` and `CommandRunner` trait objects.
- `uuid = { version = "1.29.3", features = ["v4"] }` — UUIDv4 generation.
- `chrono = "0.4.44"` — Unix timestamp parsing and UTC/local ISO-8601 formatting.
- `base64 = "0.23.1"` — Base64 encoding and decoding.

## Module Structure
```text
src/
├── lib.rs                 # Public crate exports (core, plugins, ui)
├── main.rs                # Tokio runtime bootstrap, main-thread hotkey setup, eframe launch
├── core/
│   ├── mod.rs
│   ├── plugin.rs          # LauncherPlugin trait, ActionItem, ExecutionOutcome, PluginError
│   ├── registry.rs        # PluginRegistry: prefix routing + nucleo-matcher fuzzy ranking
│   └── runtime.rs         # WorkerRequest / UiEvent channel protocol + tokio worker loop
├── ui/
│   ├── mod.rs
│   ├── app.rs             # DevSpotApp (eframe::App), spotlight UX, keyboard nav, arboard clipboard
│   └── hotkey.rs          # GlobalHotKeyManager (main thread) + listener std::thread
└── plugins/
    ├── mod.rs
    ├── dev_utils.rs       # DevUtilsPlugin: uuid, epoch, b64, b64d
    └── port_killer.rs     # PortKillerPlugin: macOS TCP lsof scanner + kill -9, CommandRunner seam
```

## Core Abstractions (`src/core/`)

### `LauncherPlugin` Trait (`src/core/plugin.rs`)
Plugins are isolated `Send + Sync` modules with zero dependency on `egui` or `eframe`:
- `fn id(&self) -> &'static str` — Unique plugin identifier (e.g., `"dev_utils"`, `"port_killer"`).
- `fn display_name(&self) -> &'static str` — Human-readable name for overview hints.
- `fn prefixes(&self) -> &'static [&'static str]` — Trigger prefixes owned by this plugin (e.g., `&["uuid", "epoch", "b64", "b64d"]`, `&["port"]`).
- `fn matches(&self, query: &str) -> bool` — Whether the plugin responds to the raw query.
- `async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError>` — Produces matching `ActionItem` entries asynchronously.
- `async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError>` — Executes the selected `ActionItem` and returns an `ExecutionOutcome`.

### Data Models
- **`ActionItem`**: `id: String`, `plugin_id: &'static str`, `title: String`, `subtitle: String`, `badge: Option<String>`, `payload: String`, `score_hint: Option<u32>`.
- **`ExecutionOutcome`**:
  - `CopyToClipboard { text: String, notice: Option<String>, hide_after: bool }`
  - `RunCommand { notice: Option<String>, refresh_query: bool, hide_after: bool }`
  - `HideWindow`
  - `Refresh`
- **`PluginError`**: `thiserror::Error` variants `InvalidInput(String)`, `CommandFailed { command: String, reason: String }`, `PermissionDenied(String)`, `Clipboard(String)`, `Internal(#[from] anyhow::Error)`.

### `PluginRegistry` (`src/core/registry.rs`)
- Maintains `Vec<Arc<dyn LauncherPlugin>>` and a case-insensitive prefix map (`HashMap<&'static str, usize>`).
- Routes queries:
  - Empty/whitespace queries return quick-help / overview `ActionItem`s for registered plugins.
  - Queries matching a registered prefix dispatch directly to that plugin.
  - Unprefixed queries fan out across matching plugins (or fall back to plugin overview hints) and rank results with `nucleo_matcher::Matcher`.
- Looks up target plugins by `item.plugin_id` when executing actions.

## Threading & Async Channel Protocol (`src/core/runtime.rs` & `src/ui/`)

1. **Main Thread (`eframe` + `global-hotkey`):**
   - On macOS, `GlobalHotKeyManager::new()` must be created and owned on the main thread.
   - `DevSpotApp` implements `eframe::App` (`logic`, `ui`, `clear_color`).
   - `DevSpotApp` never runs `std::process::Command`, `tokio::runtime::Handle::block_on`, or blocking channel `recv()` calls; it only uses non-blocking `try_recv()` and `try_send()`.

2. **Dedicated Hotkey Listener (`std::thread` in `src/ui/hotkey.rs`):**
   - Blocks on `GlobalHotKeyEvent::receiver().recv()`.
   - When `HotKeyState::Pressed` matches the registered `Option + Space` hotkey ID, sends `UiEvent::ToggleVisibility` over `ui_tx` and calls `ctx.request_repaint()`.
   - Calling `ctx.request_repaint()` is critical because `eframe` stops calling `ui()` while hidden (`ViewportCommand::Visible(false)`), and `request_repaint()` wakes `App::logic()` so the window can show and request input focus immediately.

3. **Background `tokio` Worker (`src/core/runtime.rs`):**
   - Receives `WorkerRequest` over a bounded `tokio::sync::mpsc::Receiver<WorkerRequest>`:
     - `WorkerRequest::Query { request_id: u64, raw_input: String }`
     - `WorkerRequest::Execute { request_id: u64, item: ActionItem }`
     - `WorkerRequest::Shutdown`
   - Dispatches queries/executions on the `tokio` runtime (canceling or ignoring superseded query work as appropriate) and sends `UiEvent` over `tokio::sync::mpsc::UnboundedSender<UiEvent>`, followed immediately by `ctx.request_repaint()`:
     - `UiEvent::ToggleVisibility`
     - `UiEvent::QueryResults { request_id: u64, items: Vec<ActionItem> }`
     - `UiEvent::QueryError { request_id: u64, message: String }`
     - `UiEvent::Executed { request_id: u64, outcome: ExecutionOutcome }`
     - `UiEvent::ExecutionError { request_id: u64, message: String }`
     - `UiEvent::StatusNotice(String)`
   - `DevSpotApp` increments `current_request_id: u64` on every input change and discards any `QueryResults` / `QueryError` whose `request_id != self.current_request_id`.

## Phase 1 Plugins (`src/plugins/`)

### Plugin 1: Dev Utilities (`src/plugins/dev_utils.rs`)
- **Prefixes:** `uuid`, `epoch`, `b64`, `b64d`
- **`uuid`:** Generates a fresh UUIDv4 (`uuid::Uuid::new_v4()`). `execute` copies to clipboard and hides window.
- **`epoch` / `epoch now` / `epoch <timestamp>`:**
  - `epoch` or `epoch now` shows current Unix seconds & milliseconds plus UTC and local ISO-8601 representations.
  - `epoch <timestamp>` parses signed integers (`i64`), auto-detects seconds vs. milliseconds (e.g., `abs >= 1_000_000_000_000` treated as ms), handles pre-1970 negative timestamps and out-of-range overflow errors gracefully, and formats UTC & local ISO-8601 strings.
- **`b64 <text>` / `b64d <base64>`:**
  - `b64 <text>` Base64-encodes UTF-8 input.
  - `b64d <base64>` decodes Base64 (supporting standard/URL-safe or reporting invalid Base64/non-UTF-8 cleanly without panicking).

### Plugin 2: macOS TCP Port Scanner & Killer (`src/plugins/port_killer.rs`)
- **Prefix:** `port` (with optional port number or process name filter)
- **Testability Seam (`CommandRunner` + `parse_lsof_output`):**
  - `#[async_trait] pub trait CommandRunner: Send + Sync` abstracts subprocess invocation (`TokioCommandRunner` uses `tokio::process::Command`; unit tests inject mocks).
  - `pub fn parse_lsof_output(raw: &[u8]) -> Vec<PortEntry>` is a pure function handling `String::from_utf8_lossy`, macOS `\x20` escaped process names, IPv4 (`*:3000`, `127.0.0.1:8080`) and IPv6 (`[::1]:8000`, `[::]:5432`) endpoints, malformed/truncated rows, non-numeric PIDs/ports, and duplicate sockets.
- **Execution:** Validates `pid > 0`, runs `kill -9 <pid>` via `CommandRunner`, maps `Operation not permitted` to `PluginError::PermissionDenied`, and returns `ExecutionOutcome::RunCommand { notice, refresh_query: true, hide_after: false }`.

## macOS Permission & Error Handling Policy
- **Zero `.unwrap()` / `.expect()` in production code.** All fallible paths propagate `PluginError` / `HotkeyError` / `anyhow::Error` or surface an inline `StatusBanner::Error` in the spotlight UI.
- **Hotkey / Accessibility Permissions:** If `GlobalHotKeyManager` initialization or registration fails, `devspot` logs/surfaces a non-fatal status banner explaining the macOS Accessibility/Input Monitoring requirement rather than panicking.
- **Clipboard Failures:** `arboard::Clipboard` initialization or `set_text` errors display in the status bar without closing or crashing the launcher.
- **Process Kill Permissions:** `kill -9` on privileged/system processes returns a clear permission error notice in the UI.

## Extensibility & Acceptance Criteria
- Future plugins (`repo`, `clip`, `docker`) only need to implement `LauncherPlugin` and register in `PluginRegistry`.
- **Acceptance Criteria:**
  1. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass with zero warnings.
  2. Zero `.unwrap()` / `.expect()` calls in non-test code.
  3. Zero blocking I/O or subprocess calls on the `eframe` UI thread.
  4. `Option + Space` wakes and focuses the spotlight window even when hidden, and `Esc` hides it.
  5. `PluginRegistry`, `DevUtilsPlugin`, and `PortKillerPlugin` (`parse_lsof_output` + mocked `CommandRunner`) have comprehensive unit test coverage for malformed, empty, and permission-denied cases.
