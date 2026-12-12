use std::path::{Path, PathBuf};
use std::sync::RwLock;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use crate::core::plugin::PluginError;
use crate::core::terminal::TerminalApp;

/// Configured external code editor / IDE for opening discovered projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub app: Option<String>,
}

/// Top-level `devspot` configuration persisted at `~/.config/devspot/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevSpotConfig {
    pub project_roots: Vec<String>,
    pub max_scan_depth: usize,
    pub app_roots: Vec<String>,
    pub file_roots: Vec<String>,
    pub file_max_depth: usize,
    pub terminal: TerminalApp,
    pub editors: Vec<EditorConfig>,
}

impl Default for DevSpotConfig {
    fn default() -> Self {
        Self {
            project_roots: vec![
                "~/Desktop/Projects".to_string(),
                "~/Projects".to_string(),
                "~/Developer".to_string(),
                "~/RiderProjects".to_string(),
            ],
            max_scan_depth: 3,
            app_roots: vec![
                "/Applications".to_string(),
                "/System/Applications".to_string(),
                "~/Applications".to_string(),
            ],
            file_roots: vec![
                "~/Desktop".to_string(),
                "~/Documents".to_string(),
                "~/Downloads".to_string(),
            ],
            file_max_depth: 4,
            terminal: TerminalApp::Terminal,
            editors: vec![
                EditorConfig {
                    name: "Cursor".to_string(),
                    command: "cursor".to_string(),
                    args: Vec::new(),
                    app: Some("Cursor".to_string()),
                },
                EditorConfig {
                    name: "VS Code".to_string(),
                    command: "code".to_string(),
                    args: Vec::new(),
                    app: Some("Visual Studio Code".to_string()),
                },
                EditorConfig {
                    name: "Rider".to_string(),
                    command: "rider".to_string(),
                    args: Vec::new(),
                    app: Some("Rider".to_string()),
                },
                EditorConfig {
                    name: "Antigravity".to_string(),
                    command: "agy".to_string(),
                    args: Vec::new(),
                    app: Some("Antigravity".to_string()),
                },
            ],
        }
    }
}

/// Expands leading `~` or `~/...` against `$HOME` without panicking.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

/// Replaces a leading `home_dir` prefix with `~` / `~/...` for display.
pub fn format_display_path(path: &Path, home_dir: Option<&Path>) -> String {
    if let Some(home) = home_dir
        && let Ok(rel) = path.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

/// Returns the default configuration file path (`$HOME/.config/devspot/config.toml`).
pub fn default_config_path() -> Result<PathBuf, PluginError> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| PluginError::Internal(anyhow!("HOME environment variable is not set")))?;
    Ok(PathBuf::from(home)
        .join(".config")
        .join("devspot")
        .join("config.toml"))
}

/// Clean documented default TOML template matching `DevSpotConfig::default()`.
pub fn default_template_toml() -> &'static str {
    r#"# devspot configuration (~/.config/devspot/config.toml)

# Directories scanned for Git repositories and project markers.
project_roots = [
  "~/Desktop/Projects",
  "~/Projects",
  "~/Developer",
  "~/RiderProjects",
]

# Maximum directory traversal depth inside each project root.
max_scan_depth = 3

# Directories scanned for macOS .app bundles.
app_roots = [
  "/Applications",
  "/System/Applications",
  "~/Applications",
]

# Directories scanned for documents and local files.
file_roots = [
  "~/Desktop",
  "~/Documents",
  "~/Downloads",
]

# Maximum directory traversal depth inside each file root.
file_max_depth = 4

# Default macOS terminal ("terminal", "iterm", "warp", "ghostty").
terminal = "terminal"

# Editors shown in the Repo Opener action menu (Tab / Cmd+K / Enter).
[[editors]]
name = "Cursor"
command = "cursor"
app = "Cursor"
args = []

[[editors]]
name = "VS Code"
command = "code"
app = "Visual Studio Code"
args = []

[[editors]]
name = "Rider"
command = "rider"
app = "Rider"
args = []

[[editors]]
name = "Antigravity"
command = "agy"
app = "Antigravity"
args = []
"#
}

/// Thread-safe configuration store tracking a monotonic revision counter for cache invalidation.
pub struct ConfigStore {
    path: PathBuf,
    state: RwLock<(u64, DevSpotConfig)>,
}

impl ConfigStore {
    pub fn new(path: PathBuf, config: DevSpotConfig) -> Self {
        Self {
            path,
            state: RwLock::new((0, config)),
        }
    }

    pub fn in_memory(config: DevSpotConfig) -> Self {
        Self::new(PathBuf::from("devspot-in-memory.toml"), config)
    }

    pub fn load_or_create(path: PathBuf) -> Result<Self, PluginError> {
        if path.exists() {
            let config = read_and_parse_config(&path)?;
            return Ok(Self::new(path, config));
        }

        write_default_template(&path)?;
        Ok(Self::new(path, DevSpotConfig::default()))
    }

    pub fn load_or_default_graceful(path: PathBuf) -> (Self, Option<String>) {
        if !path.exists() {
            return (Self::new(path, DevSpotConfig::default()), None);
        }

        match read_and_parse_config(&path) {
            Ok(config) => (Self::new(path, config), None),
            Err(err) => (
                Self::new(path, DevSpotConfig::default()),
                Some(format!("Using default config: {err}")),
            ),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn revision(&self) -> u64 {
        self.state.read().unwrap_or_else(|e| e.into_inner()).0
    }

    pub fn config(&self) -> DevSpotConfig {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    pub fn snapshot(&self) -> (u64, DevSpotConfig) {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        (guard.0, guard.1.clone())
    }

    pub fn with_config<R>(&self, f: impl FnOnce(&DevSpotConfig) -> R) -> R {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        f(&guard.1)
    }

    pub fn reload_sync(&self) -> Result<u64, PluginError> {
        let parsed = read_and_parse_config(&self.path)?;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.0 = guard.0.saturating_add(1);
        guard.1 = parsed;
        Ok(guard.0)
    }

    pub async fn reload(&self) -> Result<u64, PluginError> {
        let path = self.path.clone();
        let parsed = tokio::task::spawn_blocking(move || read_and_parse_config(&path))
            .await
            .map_err(|err| PluginError::Internal(anyhow!("Config reload task failed: {err}")))??;

        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.0 = guard.0.saturating_add(1);
        guard.1 = parsed;
        Ok(guard.0)
    }

    pub async fn ensure_config_file(&self) -> Result<PathBuf, PluginError> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            if !path.exists() {
                write_default_template(&path)?;
            }
            Ok(path)
        })
        .await
        .map_err(|err| PluginError::Internal(anyhow!("Config creation task failed: {err}")))?
    }
}

fn read_and_parse_config(path: &Path) -> Result<DevSpotConfig, PluginError> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        PluginError::Internal(anyhow!("Failed to read `{}`: {err}", path.display()))
    })?;
    toml::from_str::<DevSpotConfig>(&raw).map_err(|err| {
        PluginError::InvalidInput(format!("Invalid TOML in `{}`: {err}", path.display()))
    })
}

fn write_default_template(path: &Path) -> Result<(), PluginError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            PluginError::Internal(anyhow!(
                "Failed to create config directory `{}`: {err}",
                parent.display()
            ))
        })?;
    }
    std::fs::write(path, default_template_toml()).map_err(|err| {
        PluginError::Internal(anyhow!(
            "Failed to write default config `{}`: {err}",
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-cfg-{name}-{nanos}-{seq}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn default_template_parses_into_default_config() {
        let parsed: DevSpotConfig =
            toml::from_str(default_template_toml()).expect("template parses cleanly");
        assert_eq!(parsed, DevSpotConfig::default());
    }

    #[test]
    fn expand_tilde_expands_home_prefix_and_leaves_absolute_relative_and_otheruser_paths() {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from);
        if let Some(home_dir) = home {
            assert_eq!(expand_tilde("~"), home_dir);
            assert_eq!(expand_tilde("~/Projects"), home_dir.join("Projects"));
        }
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        assert_eq!(
            expand_tilde("relative/path"),
            PathBuf::from("relative/path")
        );
        assert_eq!(expand_tilde("~otheruser"), PathBuf::from("~otheruser"));
        assert_eq!(expand_tilde("~other/dir"), PathBuf::from("~other/dir"));
        assert_eq!(expand_tilde(""), PathBuf::from(""));
    }

    #[test]
    fn format_display_path_abbreviates_home_and_falls_back() {
        let home = Path::new("/Users/beqa");
        assert_eq!(format_display_path(home, Some(home)), "~");
        assert_eq!(
            format_display_path(Path::new("/Users/beqa/Documents/cv.pdf"), Some(home)),
            "~/Documents/cv.pdf"
        );
        assert_eq!(
            format_display_path(Path::new("/Applications/Safari.app"), Some(home)),
            "/Applications/Safari.app"
        );
        assert_eq!(
            format_display_path(Path::new("/Users/beqa/Documents"), None),
            "/Users/beqa/Documents"
        );
    }

    #[test]
    fn load_or_default_graceful_surfaces_parse_error_without_panicking() {
        let dir = unique_temp_dir("graceful");
        let cfg_path = dir.join("config.toml");

        let (missing_store, warning) = ConfigStore::load_or_default_graceful(cfg_path.clone());
        assert!(warning.is_none());
        assert_eq!(missing_store.config(), DevSpotConfig::default());
        assert!(!cfg_path.exists());

        std::fs::write(&cfg_path, "max_scan_depth = \"not-a-number\"").expect("write invalid");
        let (invalid_store, warning) = ConfigStore::load_or_default_graceful(cfg_path.clone());
        assert!(warning.is_some());
        assert_eq!(invalid_store.config(), DevSpotConfig::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_create_creates_default_reads_existing_and_errors_on_malformed() {
        let dir = unique_temp_dir("load-or-create");
        let cfg_path = dir.join("nested").join("config.toml");

        let created = ConfigStore::load_or_create(cfg_path.clone()).expect("create default");
        assert!(cfg_path.exists());
        assert_eq!(created.revision(), 0);
        assert_eq!(created.config(), DevSpotConfig::default());
        let written = std::fs::read_to_string(&cfg_path).expect("read template");
        assert_eq!(written, default_template_toml());

        std::fs::write(&cfg_path, "max_scan_depth = 7\nterminal = \"warp\"\n")
            .expect("write custom");
        let loaded = ConfigStore::load_or_create(cfg_path.clone()).expect("load custom");
        assert_eq!(loaded.config().max_scan_depth, 7);
        assert_eq!(loaded.config().terminal, TerminalApp::Warp);

        std::fs::write(&cfg_path, "commands = [invalid").expect("write malformed");
        let err = match ConfigStore::load_or_create(cfg_path.clone()) {
            Ok(_) => panic!("malformed should error"),
            Err(err) => err,
        };
        assert!(matches!(err, PluginError::InvalidInput(_)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_full_custom_toml_across_terminals_editors_app_and_file_roots() {
        for (term_str, expected_term) in [
            ("iterm", TerminalApp::ITerm),
            ("warp", TerminalApp::Warp),
            ("ghostty", TerminalApp::Ghostty),
        ] {
            let raw = format!(
                r#"
project_roots = ["~/Code", "/opt/repos"]
max_scan_depth = 4
app_roots = ["/Applications", "~/Apps"]
file_roots = ["~/Docs", "/tmp/files"]
file_max_depth = 6
terminal = "{term_str}"

[[editors]]
name = "Zed"
command = "zed"
args = ["--wait"]
app = "Zed"
"#
            );

            let parsed: DevSpotConfig = toml::from_str(&raw).expect("parse custom config");
            assert_eq!(parsed.project_roots, vec!["~/Code", "/opt/repos"]);
            assert_eq!(parsed.max_scan_depth, 4);
            assert_eq!(parsed.app_roots, vec!["/Applications", "~/Apps"]);
            assert_eq!(parsed.file_roots, vec!["~/Docs", "/tmp/files"]);
            assert_eq!(parsed.file_max_depth, 6);
            assert_eq!(parsed.terminal, expected_term);
            assert_eq!(parsed.editors.len(), 1);
            assert_eq!(parsed.editors[0].name, "Zed");
            assert_eq!(parsed.editors[0].args, vec!["--wait"]);
            assert_eq!(parsed.editors[0].app.as_deref(), Some("Zed"));
        }
    }

    #[test]
    fn legacy_commands_field_is_ignored_gracefully() {
        let raw = r#"
max_scan_depth = 5

[[commands]]
trigger = "gh"
title = "GitHub"
kind = "url"
target = "https://github.com"
"#;
        let parsed: DevSpotConfig = toml::from_str(raw).expect("legacy config parses");
        assert_eq!(parsed.max_scan_depth, 5);
        assert_eq!(parsed.file_max_depth, 4);
    }

    #[tokio::test]
    async fn reload_bumps_revision_only_on_valid_toml_and_ensure_creates_file() {
        let dir = unique_temp_dir("reload");
        let cfg_path = dir.join("nested").join("config.toml");

        let store = Arc::new(ConfigStore::new(cfg_path.clone(), DevSpotConfig::default()));
        assert_eq!(store.revision(), 0);

        let created = store.ensure_config_file().await.expect("ensure file");
        assert_eq!(created, cfg_path);
        assert!(cfg_path.exists());

        std::fs::write(
            &cfg_path,
            "max_scan_depth = 5\nterminal = \"iterm\"\nfile_max_depth = 7\n",
        )
        .expect("write valid toml");

        let rev = store.reload().await.expect("reload succeeds");
        assert_eq!(rev, 1);
        assert_eq!(store.config().max_scan_depth, 5);
        assert_eq!(store.config().terminal, TerminalApp::ITerm);
        assert_eq!(store.config().file_max_depth, 7);

        // Second valid reload increments monotonically to 2
        std::fs::write(&cfg_path, "max_scan_depth = 8\nterminal = \"ghostty\"\n")
            .expect("write second valid toml");
        let rev2 = store.reload().await.expect("second reload succeeds");
        assert_eq!(rev2, 2);
        let (snap_rev, snap_cfg) = store.snapshot();
        assert_eq!(snap_rev, 2);
        assert_eq!(snap_cfg.max_scan_depth, 8);
        assert_eq!(snap_cfg.terminal, TerminalApp::Ghostty);

        // Malformed TOML preserves (revision, config) on both reload() and reload_sync()
        std::fs::write(&cfg_path, "broken = [").expect("write broken toml");
        let err = store.reload().await.expect_err("invalid reload errors");
        assert!(matches!(err, PluginError::InvalidInput(_)));
        assert_eq!(store.revision(), 2);
        assert_eq!(store.config().max_scan_depth, 8);

        let sync_err = store.reload_sync().expect_err("invalid sync reload errors");
        assert!(matches!(sync_err, PluginError::InvalidInput(_)));
        assert_eq!(store.snapshot(), (2, snap_cfg.clone()));

        // Missing file surfaces Internal error and preserves previous state
        std::fs::remove_file(&cfg_path).expect("remove config file");
        let missing_err = store.reload().await.expect_err("missing reload errors");
        assert!(matches!(missing_err, PluginError::Internal(_)));
        assert_eq!(store.snapshot(), (2, snap_cfg));

        // Concurrent readers do not panic or observe torn state
        std::fs::write(&cfg_path, "max_scan_depth = 9\n").expect("rewrite valid");
        let mut handles = Vec::new();
        for i in 0..8 {
            let s = Arc::clone(&store);
            handles.push(tokio::spawn(async move {
                if i % 2 == 0 {
                    let _ = s.reload().await;
                } else {
                    let (r, c) = s.snapshot();
                    assert!(r >= 2);
                    assert!(c.max_scan_depth == 8 || c.max_scan_depth == 9);
                }
            }));
        }
        for handle in handles {
            handle.await.expect("concurrent config task");
        }
        assert!(store.revision() >= 3);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
