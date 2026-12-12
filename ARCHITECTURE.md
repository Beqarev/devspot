# `devspot` Architecture

## Overview
`devspot` is a fast, keyboard-driven floating developer spotlight launcher for macOS written in Rust (`edition = "2024"`). It runs an `eframe` / `egui` borderless always-on-top window on the main thread, toggles visibility via a global `Option + Space` hotkey, and executes all plugin queries, filesystem discovery, shell commands, and Docker/process operations off the UI thread on a `tokio` multi-threaded runtime.

## Crate Dependencies (`Cargo.toml`)
- `eframe = "0.38.0"` & `egui = "0.38.0"` — Borderless, floating, always-on-top spotlight UI (`App::logic`, `App::ui`, `App::clear_color`).
- `global-hotkey = "0.11.0"` — Global `Option + Space` (`Modifiers::ALT` + `Code::Space`) shortcut registration on macOS.
- `nucleo-matcher = "0.3.1"` — Helix-grade fuzzy matching and score ranking.
- `tokio = { version = "1.54.1", features = ["rt-multi-thread", "process", "sync", "time", "macros"] }` — Background async runtime for plugin queries, `spawn_blocking` filesystem scans, and subprocess execution.
- `arboard = "3.7.0"` — Cross-platform clipboard integration.
- `anyhow = "1.0.105"` & `thiserror = "2.0.21"` — Structured error handling without `.unwrap()` or `.expect()` in production code.
- `async-trait = "0.1.92"` — Async methods on `LauncherPlugin` and `CommandRunner` trait objects.
- `uuid = { version = "1.29.3", features = ["v4"] }` — UUIDv4 generation.
- `chrono = "0.4.44"` — Unix timestamp parsing and UTC/local ISO-8601 formatting.
- `base64 = "0.23.1"` — Base64 encoding and decoding.
- `serde = { version = "1.0.230", features = ["derive"] }` & `toml = "1.0"` — Typed deserialization of `~/.config/devspot/config.toml` into `DevSpotConfig`.
- `walkdir = "2.5.1"` — Bounded-depth directory traversal for local project/Git repository discovery inside `tokio::task::spawn_blocking`.

## Module Structure
```text
src/
├── lib.rs                 # Public crate exports (core, plugins, ui)
├── main.rs                # ConfigStore init, Tokio runtime, 5-plugin registration, eframe launch
├── core/
│   ├── mod.rs
│   ├── command.rs         # CommandOutput, CommandRunner (run, run_in_dir, spawn_detached), TokioCommandRunner
│   ├── config.rs          # DevSpotConfig, EditorConfig, CustomCommandConfig, ConfigStore (RwLock<(u64, DevSpotConfig)>)
│   ├── plugin.rs          # LauncherPlugin (+ overview_hints, secondary_actions), ActionItem, ExecutionOutcome (+ ShowActions)
│   ├── registry.rs        # PluginRegistry: dynamic overview_hints, prefix routing, unprefixed merge, secondary_actions
│   ├── runtime.rs         # WorkerRequest (+ SecondaryActions) / UiEvent (+ ActionMenu) + tokio worker loop
│   └── terminal.rs        # macOS terminal launcher (Terminal, ITerm, Warp, Ghostty) + shell/AppleScript escaping
├── ui/
│   ├── mod.rs
│   ├── app.rs             # DevSpotApp, ActionMenuState sub-menu overlay (Tab/Cmd+K & ShowActions), dynamic footer hints
│   └── hotkey.rs          # GlobalHotKeyManager (main thread) + listener std::thread
└── plugins/
    ├── mod.rs
    ├── custom_commands.rs # CustomCommandsPlugin: cmd, config (open/reload/copy path), direct 1-word triggers
    ├── dev_utils.rs       # DevUtilsPlugin: uuid, epoch, b64, b64d
    ├── docker.rs          # DockerPlugin: docker/dk container toggle + secondary_actions menu
    ├── port_killer.rs     # PortKillerPlugin: macOS TCP lsof scanner + kill -9
    └── repo_opener.rs     # RepoOpenerPlugin: repo/p walkdir discovery + 30s/revision cache + ShowActions
```

## Core Abstractions (`src/core/`)

### `LauncherPlugin` Trait (`src/core/plugin.rs`)
Plugins are isolated `Send + Sync` modules with zero dependency on `egui` or `eframe`:
- `fn id(&self) -> &'static str`
- `fn display_name(&self) -> &'static str`
- `fn prefixes(&self) -> &'static [&'static str]`
- `fn matches(&self, query: &str) -> bool`
- `async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError>`
- `async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError>`
- `fn overview_hints(&self) -> Vec<(String, String, String)>` — Optional `(prefix_payload, title, subtitle)` overview rows.
- `async fn secondary_actions(&self, item: &ActionItem) -> Result<Option<(String, Vec<ActionItem>)>, PluginError>` — Optional contextual action menu (`Tab` / `Cmd+K`).

### Data Models
- **`ActionItem`**: `id: String`, `plugin_id: &'static str`, `title: String`, `subtitle: String`, `badge: Option<String>`, `payload: String`, `score_hint: Option<u32>`, `has_secondary_actions: bool`.
- **`ExecutionOutcome`**:
  - `CopyToClipboard { text: String, notice: Option<String>, hide_after: bool }`
  - `RunCommand { notice: Option<String>, refresh_query: bool, hide_after: bool }`
  - `ShowActions { title: String, items: Vec<ActionItem> }`
  - `HideWindow`
  - `Refresh`
- **`PluginError`**: `thiserror::Error` variants `InvalidInput(String)`, `CommandFailed { command: String, reason: String }`, `PermissionDenied(String)`, `Clipboard(String)`, `Internal(#[from] anyhow::Error)`.

### Shared Subprocess Seam (`src/core/command.rs`)
- Promotes `CommandOutput`, `CommandRunner`, and `TokioCommandRunner` out of `port_killer.rs` (re-exported from `port_killer.rs` for compatibility).
- `CommandRunner::run_in_dir(program, args, cwd)` defaults to `self.run(program, args)`.
- `CommandRunner::spawn_detached(program, args, cwd)` defaults to `self.run_in_dir(program, args, cwd)` so `run`-only test mocks compile unchanged.
- `TokioCommandRunner::spawn_detached` uses `Stdio::null()` without `kill_on_drop(true)` and returns immediately once the OS accepts the child process.

### macOS Terminal Launcher (`src/core/terminal.rs`)
- Supports `TerminalApp::{Terminal, ITerm, Warp, Ghostty}`:
  - `open_directory`: invokes `open -a <AppName> <dir>` via `CommandRunner::spawn_detached`.
  - `run_interactive_command`: uses AppleScript (`Terminal`, `iTerm`), `open -na Ghostty --args`, or `Terminal.app` fallback for `Warp` (which lacks a `do script` AppleScript dictionary).
- `shell_escape` uses POSIX single-quote escaping (`'` -> `'\''`); `applescript_escape` escapes `\` and `"` (and strips control newlines/CRs) before embedding inside AppleScript double-quoted strings.

### Configuration & Cache Invalidation (`src/core/config.rs`)
- `ConfigStore` wraps `std::sync::RwLock<(u64, DevSpotConfig)>` pointing to `~/.config/devspot/config.toml`.
- Using `std::sync::RwLock` keeps `LauncherPlugin::matches(&self, query)` fast and synchronous, recovers cleanly from lock poisoning without `.unwrap()`, and is never held across `.await`.
- `ConfigStore::reload()` reads and parses TOML inside `tokio::task::spawn_blocking`, updating state and incrementing the monotonic `u64` revision only on valid parse. Plugins like `RepoOpenerPlugin` compare their cached `config_revision` against `ConfigStore::snapshot().0` for zero-coupling cache invalidation.
- Startup parse errors surface as a non-fatal `StatusBanner::Error` while falling back to `DevSpotConfig::default()`.

### `PluginRegistry` (`src/core/registry.rs`)
- Maintains `Vec<Arc<dyn LauncherPlugin>>` and a case-insensitive prefix map.
- Builds overview items dynamically from each plugin's `overview_hints()`.
- Unprefixed queries fan out to `matches`-positive plugins AND merge `overview_items()` (suppressing duplicate overview rows when a concrete item from the same `(plugin_id, payload)` matched), then filter and rank with `nucleo_matcher::Matcher`.
- `secondary_actions(&self, item)` delegates contextual action menu generation to `item.plugin_id`.

## Threading & Async Channel Protocol (`src/core/runtime.rs` & `src/ui/`)

1. **Main Thread (`eframe` + `global-hotkey`):**
   - `GlobalHotKeyManager::new()` is created and owned on the main thread on macOS.
   - `DevSpotApp` implements `eframe::App` (`logic`, `ui`, `clear_color`, `on_exit`) and never performs blocking I/O, `block_on`, or blocking channel `recv()`.
2. **Dedicated Hotkey Listener (`std::thread` in `src/ui/hotkey.rs`):**
   - Listens on `GlobalHotKeyEvent::receiver().recv()`, sends `UiEvent::ToggleVisibility`, and calls `ctx.request_repaint()` so `App::logic()` wakes even when `ViewportCommand::Visible(false)` is active.
3. **Background `tokio` Worker (`src/core/runtime.rs`):**
   - Handles `WorkerRequest::{Query, Execute, SecondaryActions, Shutdown}` and emits `UiEvent::{QueryResults, QueryError, Executed, ExecutionError, ActionMenu, StatusNotice}` followed by `ctx.request_repaint()`.
   - `DevSpotApp` discards stale `QueryResults`, `QueryError`, and `ActionMenu` events whose `request_id != self.current_request_id`.
4. **Action Sub-Menu Overlay (`src/ui/app.rs`):**
   - `ActionMenuState` activates on `UiEvent::ActionMenu` (`Tab` / `Cmd+K`) or `ExecutionOutcome::ShowActions` (`Enter` on a project).
   - While open, `Up`/`Down` navigate sub-actions, `Enter`/click executes and closes the menu, and `Esc` returns to search results (restoring query focus) without hiding the window.

## Plugins (`src/plugins/`)
1. **Dev Utilities (`dev_utils.rs`):** `uuid`, `epoch`, `b64`, `b64d`.
2. **TCP Port Killer (`port_killer.rs`):** `port [filter]` — async `lsof` + `kill -9 <pid>`.
3. **Repo / Project Opener (`repo_opener.rs`):** `repo` / `p` — `walkdir` inside `spawn_blocking` with 30s TTL + `config_revision` cache; `Enter` / `Tab` opens per-project action menu (Editors, Terminal, Finder, Copy Path).
4. **Docker Controller (`docker.rs`):** `docker` / `dk` — `docker ps -a` parser, `is_safe_docker_id` `[0-9a-fA-F]{12,64}` allowlist, `Enter` Start/Stop toggle, `Tab`/`Cmd+K` contextual menu (Start/Stop, Restart, Logs in Terminal, Shell in Terminal for running containers, Copy ID, Remove for stopped containers).
5. **Custom Commands & Config (`custom_commands.rs`):** `cmd`, `config`, and dynamic direct 1-word `matches` triggers from `DevSpotConfig::commands` supporting `url`, `app`, and `shell` (`in_terminal` vs detached), plus `config` (Open, Reload, Copy Path).

## macOS Permission & Error Handling Policy
- **Zero `.unwrap()` / `.expect()` in production code.** Enforced via `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]` in `src/lib.rs` and `#![deny(clippy::unwrap_used, clippy::expect_used)]` in `src/main.rs`.
- Hotkey/Accessibility errors, clipboard failures, invalid `config.toml` syntax, offline Docker daemon errors, and `kill -9` `Operation not permitted` errors all surface cleanly in `StatusBanner::Error`.
