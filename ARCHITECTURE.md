# `devspot` Architecture

## Overview
`devspot` is a fast, keyboard-driven floating Spotlight replacement and developer launcher for macOS split into two strictly decoupled layers:
1. **`devspot-core` (Rust, `edition = "2024"`):** Headless core library (`staticlib`, `cdylib`, `rlib`) owning all 5 plugins, `tokio` multi-threaded async execution, `nucleo-matcher` fuzzy ranking, `ConfigStore` hot-reload, subprocess execution, and a `UniFFI` procedural-macro boundary (`src/ffi.rs`).
2. **`DevSpotApp` (`macos-ui/`, Swift 6 + AppKit + SwiftUI):** Native borderless floating `NSPanel` using `NSVisualEffectView` vibrancy (`.hudWindow` / `.popover`), Carbon global `Option + Space` hotkey registration, and `NSPasteboard` clipboard integration.

`devspot-core` has zero UI dependencies (`eframe`/`egui` are prohibited). SwiftUI contains zero plugin, ranking, path-inspection, or formatting business logic.

## Crate Dependencies (`Cargo.toml`)
- `uniffi = { version = "0.30", features = ["cli", "tokio"] }` — Proc-macro FFI bindings (`#[derive(uniffi::Record)]`, `#[derive(uniffi::Enum)]`, `#[derive(uniffi::Object)]`, `#[derive(uniffi::Error)]`, `#[uniffi::export]`) and workspace `uniffi-bindgen` CLI binary.
- `nucleo-matcher = "0.3.1"` — Helix-grade fuzzy matching and score ranking.
- `tokio = { version = "1.54.1", features = ["rt-multi-thread", "process", "sync", "time", "macros"] }` — Multi-threaded async runtime owned by `DevSpotEngine` for plugin queries, `spawn_blocking` filesystem scans, and subprocess execution.
- `anyhow = "1.0.105"` & `thiserror = "2.0.21"` — Structured error handling without `.unwrap()` or `.expect()` in production code.
- `async-trait = "0.1.92"` — Async methods on `LauncherPlugin` and `CommandRunner` trait objects.
- `serde = { version = "1.0.230", features = ["derive"] }` & `toml = "1.0"` — Typed deserialization of `~/.config/devspot/config.toml` into `DevSpotConfig`.
- `walkdir = "2.5.1"` — Bounded-depth directory traversal inside `tokio::task::spawn_blocking`.

## Workspace & Module Structure
```text
Cargo.toml                          # devspot-core (staticlib, cdylib, rlib) + uniffi-bindgen bin
uniffi.toml                         # Swift Sendable value-type generation settings
scripts/
└── build-swift-bindings.sh         # Builds libdevspot_core.{a,dylib} & regenerates macos-ui/Generated/
src/
├── lib.rs                          # uniffi::setup_scaffolding!(), deny(unwrap_used, expect_used), core/ffi/plugins
├── ffi.rs                          # UniFFI boundary: DevSpotEngine, FfiActionItem, FfiSearchResponse, FfiExecutionOutcome, FfiError
├── bin/
│   └── uniffi-bindgen.rs           # Workspace uniffi::uniffi_bindgen_main() CLI entrypoint
├── core/
│   ├── mod.rs
│   ├── command.rs                  # CommandOutput, CommandRunner (run, run_in_dir, spawn_detached), TokioCommandRunner
│   ├── config.rs                   # DevSpotConfig, ConfigStore (RwLock<(u64, DevSpotConfig)> + reload)
│   ├── plugin.rs                   # LauncherPlugin, ActionItem, ExecutionOutcome, PluginError
│   ├── registry.rs                 # PluginRegistry: overview hints, prefix routing, unprefixed merge, nucleo ranking
│   └── terminal.rs                 # macOS terminal launcher (Terminal, ITerm, Warp, Ghostty) + shell/AppleScript escaping
└── plugins/
    ├── mod.rs
    ├── app_launcher.rs             # AppLauncherPlugin: macOS .app discovery (app / unprefixed) + secondary actions
    ├── config_cmd.rs               # ConfigPlugin: config (open/reload/copy path)
    ├── docker.rs                   # DockerPlugin: docker/dk container toggle + secondary_actions menu
    ├── file_search.rs              # FileSearchPlugin: bounded file/document discovery (file/f / unprefixed) + secondary actions
    └── repo_opener.rs              # RepoOpenerPlugin: repo/p walkdir discovery + 30s/revision cache + ShowActions
macos-ui/
├── Package.swift                   # SwiftPM manifest (DevSpotCoreFFI + DevSpotCore + DevSpotApp, no xcodebuild)
├── Generated/                      # Output of scripts/build-swift-bindings.sh
│   ├── FFI/
│   │   ├── shim.c
│   │   └── include/
│   │       ├── devspot_coreFFI.h
│   │       └── module.modulemap
│   ├── Swift/
│   │   └── devspot_core.swift
│   └── lib/
│       └── libdevspot_core.a
└── Sources/DevSpotApp/
    ├── DevSpotAppMain.swift        # @main app lifecycle, accessory activation policy
    ├── PanelController.swift       # Borderless non-activating floating NSPanel (680pt x <=460pt)
    ├── GlobalHotkeyManager.swift   # Carbon Option + Space global hotkey toggle
    ├── VisualEffectView.swift      # NSVisualEffectView wrapper (.hudWindow & .popover)
    ├── DesignTokens.swift          # DESIGN.md color, typography, spacing, radius, SF Symbol mappings
    ├── LauncherViewModel.swift     # @MainActor state & async UniFFI task bridge + NSPasteboard
    ├── SpotlightView.swift         # Root HUD container + dimmed background list + popover overlay
    ├── SearchBarView.swift         # 56pt search input, docker mode pill, Screen 3 breadcrumb chip
    ├── ResultRowView.swift         # 44pt Screen 1 single-line result row
    ├── DockerRowView.swift         # 48pt Screen 2 two-line container row
    ├── ActionPopoverView.swift     # 280pt Screen 3 bottom-right contextual action menu
    └── FooterBarView.swift         # 34pt dynamic footer bar
```

## Core Abstractions (`src/core/`)

### `LauncherPlugin` Trait (`src/core/plugin.rs`)
Plugins remain `Send + Sync` modules with zero dependency on `uniffi` or UI types:
- `fn id(&self) -> &'static str`
- `fn display_name(&self) -> &'static str`
- `fn prefixes(&self) -> &'static [&'static str]`
- `fn matches(&self, query: &str) -> bool`
- `async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError>`
- `async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError>`
- `fn overview_hints(&self) -> Vec<(String, String, String)>`
- `async fn secondary_actions(&self, item: &ActionItem) -> Result<Option<(String, Vec<ActionItem>)>, PluginError>`

### Shared Infrastructure (`src/core/`)
- **Subprocess Seam (`command.rs`):** `TokioCommandRunner` implements `run`, `run_in_dir`, and `spawn_detached` (`Stdio::null()`, detached child lifecycle).
- **Terminal Launcher (`terminal.rs`):** Supports `TerminalApp::{Terminal, ITerm, Warp, Ghostty}` with POSIX `shell_escape` and `applescript_escape`.
- **Configuration & Cache Invalidation (`config.rs`):** `ConfigStore` wraps `std::sync::RwLock<(u64, DevSpotConfig)>` pointing to `~/.config/devspot/config.toml`; monotonic `u64` revision invalidates plugin caches without lock contention across `.await`.
- **`PluginRegistry` (`registry.rs`):** Case-insensitive prefix routing, unprefixed Spotlight fan-out with overview merging, `nucleo_matcher` fuzzy ranking, and `secondary_actions` delegation.

## UniFFI Boundary & Threading Model (`src/ffi.rs`)

1. **`DevSpotEngine` Ownership:** `DevSpotEngine::new()` initializes a multi-threaded `tokio::runtime::Runtime`, loads `ConfigStore::load_or_default_graceful` (capturing any parse error in `startup_warning`), constructs `TokioCommandRunner`, and registers all 5 plugins (`app_launcher`, `file_search`, `repo_opener`, `docker`, `config`).
2. **Async Tokio Bridge (`self.runtime.spawn` + `oneshot`):**
   - Swift calls `try await engine.search(...)`, `execute(...)`, and `secondaryActions(...)` from Swift concurrency threads (`@MainActor` `LauncherViewModel` dispatching background `Task`s).
   - Exported `async fn`s spawn plugin work onto `DevSpotEngine`'s dedicated multi-thread `tokio::runtime::Runtime`, guard the `JoinHandle` with an `AbortOnDrop` RAII wrapper (propagating Swift `Task` cancellation immediately), and await a `tokio::sync::oneshot::Receiver` (which polls via atomic `Waker` with no thread-local Tokio reactor requirement, preventing `"there is no reactor running"` panics).
3. **UI-Ready Display Mapping:** `src/ffi.rs` translates internal `ActionItem`s into `FfiActionItem` (with `FfiItemCategory`, `FfiIconHint`, `FfiStatusDot`, `action_hint`, `shortcut_hint`, `is_destructive`) and `FfiSearchResponse` (`mode_prefix`, `mode_count_label`, `footer_left`, `footer_primary_label`, `footer_secondary_label`). Overview row activation emits `FfiExecutionOutcome::PrefillQuery`.

## Swift Bindings & SwiftPM Build Pipeline (`scripts/build-swift-bindings.sh` & `macos-ui/Package.swift`)
Built strictly with `cargo` and Apple SwiftPM (`swift build --package-path macos-ui`) with no `xcodebuild` dependency:
1. `cargo build --lib` produces `libdevspot_core.a` (`staticlib`) and `libdevspot_core.dylib` (`cdylib`).
2. `cargo run --bin uniffi-bindgen -- generate --library target/<profile>/libdevspot_core.dylib --language swift` emits `devspot_core.swift`, `devspot_coreFFI.h`, and `devspot_coreFFI.modulemap` (copied as `module.modulemap` alongside `shim.c` in `macos-ui/Generated/FFI/`).
3. `Package.swift` defines `DevSpotCoreFFI` (C module), `DevSpotCore` (generated Swift target in `.swiftLanguageMode(.v5)`), and `DevSpotApp` (Swift 6 executable statically linking `Generated/lib/libdevspot_core.a`, `AppKit`, and `Carbon`).

## macOS Permission & Error Handling Policy
- **Zero `.unwrap()` / `.expect()` in production Rust code.** Enforced via `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]` in `src/lib.rs` and `#![deny(clippy::unwrap_used, clippy::expect_used)]` in `src/bin/uniffi-bindgen.rs`.
- Invalid `config.toml` syntax surfaces via `DevSpotEngine::startup_warning()`, while Carbon hotkey failures, offline Docker daemon errors, and subprocess/clipboard errors surface as non-blocking banners in `SpotlightView`.
