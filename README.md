# devspot

A fast, tiny macOS developer Spotlight replacement. **Press `Option + Space`** from
anywhere and a frosted-glass command palette appears over your active window. Launch apps,
open Git projects in your editor or terminal, search local files, and start/stop Docker
containers — all running locally on your Mac in a `3.2 MB` native binary.

## What it can do

Type directly to search across everything, or use a command prefix:

| Command | Alias | What it does |
|---|---|---|
| **app** | — | Search installed macOS `.app`s with real app icons · **Enter** to launch · **Tab / ⌘K** to reveal in Finder or copy path |
| **file** | `f` | Search files & folders in `~/Desktop`, `~/Documents`, and `~/Downloads` · **Enter** to open · **Tab / ⌘K** for Terminal, Finder, or copy path |
| **repo** | `p` | Discover local Git repos & projects · **Enter** to pick Cursor, VS Code, Rider, Antigravity, Terminal, Finder, or copy path |
| **docker** | `dk` | List all Docker containers (`docker ps -a`) · **Enter** to toggle Start / Stop · **Tab / ⌘K** for Restart, Logs, Shell (`exec -it`), Copy ID, or Remove |
| **config** | — | Open, hot-reload, or copy the path of `~/.config/devspot/config.toml` |

## Install

Requirements: macOS 14 (Sonoma) or newer, [Rust](https://rustup.rs), and Apple's developer tools.

**1. Install Apple's developer tools** (skip if you've done this before):

```bash
xcode-select --install
```

**2. Install Rust** (skip if `cargo` is already installed):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**3. Clone, build, and install `devspot.app`:**

```bash
git clone https://github.com/Beqarev/devspot.git ~/devspot
cd ~/devspot
./scripts/package-app.sh
rm -rf /Applications/devspot.app && cp -R dist/devspot.app /Applications/
open /Applications/devspot.app
```

This builds the `3.2 MB` release app with its icon, signs it locally, puts it in `/Applications`,
and launches it. A magnifying-glass icon appears in your menu bar.

**4. Allow folder access.** On first search, macOS asks whether `devspot` may access your
Desktop, Documents, and Downloads folders. Click **Allow** so `file` and `repo` can scan
your local directories.

**5. Start it automatically** (optional): open **System Settings → General → Login Items &
Extensions → Open at Login**, click **`+`**, and select **`/Applications/devspot.app`**.

## How to use

1. Press **`Option + Space`** anywhere to open or hide `devspot`.
2. Start typing to search apps, files, repos, or commands — or type `repo`, `docker`, `file`, `app`, or `config`.
3. Use **`↑` / `↓`** to pick a row, then:
   - **`Enter`** — run the primary action (launch app, open project menu, or toggle Docker container).
   - **`Tab`** or **`⌘K`** — open the **Actions** menu (Editor, Terminal, Finder, Logs, Shell, Copy ID, Remove).
   - **`Esc`** — go back from the Actions menu, or hide the window.
   - **`⌘A` / `⌘C` / `⌘V` / `⌘X` / `⌘Z`** — standard text editing in the search bar.

## Config

Run `config` → **Open Config File** to create and edit `~/.config/devspot/config.toml`:

```toml
project_roots = ["~/Desktop/Projects", "~/Projects", "~/Developer", "~/RiderProjects"]
max_scan_depth = 3
terminal = "terminal" # "terminal", "iterm", "warp", or "ghostty"

[[editors]]
name = "Cursor"
command = "cursor"
app = "Cursor"

[[editors]]
name = "VS Code"
command = "code"
app = "Visual Studio Code"
```

After saving, run `config` → **Reload Config** inside `devspot` to apply changes without restarting.

## Update

After pulling new code (or changing it yourself), rebuild and replace `/Applications/devspot.app`:

```bash
cd ~/devspot && git pull && ./scripts/package-app.sh
pkill -f DevSpotApp; pkill -f devspot.app
rm -rf /Applications/devspot.app && cp -R dist/devspot.app /Applications/
open /Applications/devspot.app
```

macOS may ask for folder access again after each install, because the app is signed
locally rather than with an Apple Developer certificate.

## Uninstall

Click the menu bar icon → **Quit devspot**, then delete `/Applications/devspot.app`.

---

## For developers

Built with a headless **Rust** core (`devspot-core`, Tokio + `nucleo-matcher` + `walkdir`)
bridged via **UniFFI** to a native **SwiftUI + AppKit** (`NSPanel` + `NSVisualEffectView`)
frontend. There is no Electron, no WebView, and no Xcode project: `cargo` builds the static
library, `scripts/build-swift-bindings.sh` generates Swift bindings, and `swift build`
compiles the macOS app.

```bash
./scripts/build-swift-bindings.sh          # build devspot-core & regenerate macos-ui/Generated/
swift build --package-path macos-ui        # compile debug SwiftUI app
cargo test                                 # run Rust & FFI unit tests
cargo clippy --all-targets -- -D warnings  # strict lint check
```

| Path | Role |
|---|---|
| `src/core/` | `LauncherPlugin` trait, `PluginRegistry` (`nucleo-matcher`), `ConfigStore`, `CommandRunner`, macOS `TerminalApp` launcher. |
| `src/plugins/` | Isolated plugins: `app_launcher`, `file_search`, `repo_opener`, `docker`, `config_cmd`. |
| `src/ffi.rs` | `UniFFI` async bridge (`DevSpotEngine`) running plugin futures on Tokio with cancellation. |
| `scripts/` | `build-swift-bindings.sh` (UniFFI codegen) and `package-app.sh` (creates `dist/devspot.app`). |
| `macos-ui/Sources/DevSpotApp/` | `NSPanel` floating HUD, `.hudWindow` vibrancy, Carbon `Option + Space` hotkey, and SwiftUI views. |

**No Accessibility permission needed.** `devspot` registers `Option + Space` via Carbon's
`RegisterEventHotKey`, so macOS doesn't require Accessibility or Input Monitoring access.

**Tiny & zero cost when idle.** The release binary is **`3.2 MB`**, links only built-in
Apple frameworks (`AppKit`, `Carbon`, `SwiftUI`, `QuartzCore`, `Foundation`), and idles at
~0% CPU waiting on the hotkey event.
