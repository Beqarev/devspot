use std::future::Future;
use std::sync::Arc;

use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::core::command::TokioCommandRunner;
use crate::core::config::{ConfigStore, DevSpotConfig, default_config_path};
use crate::core::plugin::{ActionItem, ExecutionOutcome, PluginError};
use crate::core::registry::PluginRegistry;
use crate::plugins::app_launcher::AppLauncherPlugin;
use crate::plugins::config_cmd::ConfigPlugin;
use crate::plugins::docker::DockerPlugin;
use crate::plugins::file_search::FileSearchPlugin;
use crate::plugins::repo_opener::RepoOpenerPlugin;

const REPO_SUBTITLE_SUFFIX: &str = " • Enter or Tab for actions";

/// Errors surfaced across the UniFFI boundary to Swift.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("Invalid input: {message}")]
    InvalidInput { message: String },

    #[error("Command `{command}` failed: {reason}")]
    CommandFailed { command: String, reason: String },

    #[error("Permission denied: {message}")]
    PermissionDenied { message: String },

    #[error("Clipboard error: {message}")]
    Clipboard { message: String },

    #[error("{message}")]
    Internal { message: String },
}

impl From<PluginError> for FfiError {
    fn from(err: PluginError) -> Self {
        match err {
            PluginError::InvalidInput(message) => Self::InvalidInput { message },
            PluginError::CommandFailed { command, reason } => {
                Self::CommandFailed { command, reason }
            }
            PluginError::PermissionDenied(message) => Self::PermissionDenied { message },
            PluginError::Clipboard(message) => Self::Clipboard { message },
            PluginError::Internal(inner) => Self::Internal {
                message: inner.to_string(),
            },
        }
    }
}

/// UI category tag for result rows and contextual action menu grouping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiItemCategory {
    Repo,
    App,
    File,
    Config,
    Docker,
    Action,
    UtilityAction,
}

/// Container lifecycle indicator for Docker rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStatusDot {
    Running,
    Stopped,
}

/// Semantic icon identifier translated to SF Symbols by the macOS UI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiIconHint {
    Folder,
    App,
    Document,
    Docker,
    Config,
    Editor,
    Terminal,
    Finder,
    Copy,
    Play,
    Stop,
    Restart,
    Logs,
    Trash,
}

/// UI-ready action row exposed over UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActionItem {
    pub id: String,
    pub plugin_id: String,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<String>,
    pub payload: String,
    pub has_secondary_actions: bool,
    pub category: FfiItemCategory,
    pub icon_hint: FfiIconHint,
    pub icon_path: Option<String>,
    pub status_dot: Option<FfiStatusDot>,
    pub action_hint: Option<String>,
    pub shortcut_hint: Option<String>,
    pub is_destructive: bool,
}

/// Contextual action menu returned for `Tab` / `Cmd+K` or `ShowActions` outcomes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActionMenu {
    pub title: String,
    pub items: Vec<FfiActionItem>,
}

/// Outcome returned after executing an `FfiActionItem`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiExecutionOutcome {
    CopyToClipboard {
        text: String,
        notice: Option<String>,
        hide_after: bool,
    },
    RunCommand {
        notice: Option<String>,
        refresh_query: bool,
        hide_after: bool,
    },
    ShowActions {
        menu: FfiActionMenu,
    },
    PrefillQuery {
        query: String,
    },
    HideWindow,
    Refresh,
}

/// Search response payload containing ranked items and mode/footer metadata.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSearchResponse {
    pub mode_prefix: Option<String>,
    pub mode_count_label: Option<String>,
    pub items: Vec<FfiActionItem>,
    pub footer_left: String,
    pub footer_primary_label: String,
    pub footer_secondary_label: Option<String>,
}

/// Aborts the spawned Tokio task immediately when the awaiting future is dropped (e.g. Swift Task cancellation).
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Headless `devspot` engine exported to Swift via UniFFI.
#[derive(uniffi::Object)]
pub struct DevSpotEngine {
    runtime: Runtime,
    registry: Arc<PluginRegistry>,
    startup_warning: Option<String>,
}

#[uniffi::export]
impl DevSpotEngine {
    /// Initializes the multi-threaded Tokio runtime, loads `config.toml` gracefully, and registers all plugins.
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, FfiError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|err| FfiError::Internal {
                message: format!("Failed to initialize Tokio runtime: {err}"),
            })?;

        let (config_store, startup_warning) = match default_config_path() {
            Ok(path) => ConfigStore::load_or_default_graceful(path),
            Err(err) => (
                ConfigStore::in_memory(DevSpotConfig::default()),
                Some(format!("Using default config: {err}")),
            ),
        };

        let config_store = Arc::new(config_store);
        let runner = Arc::new(TokioCommandRunner::new());
        let registry = build_default_registry(config_store, runner)?;

        Ok(Arc::new(Self {
            runtime,
            registry: Arc::new(registry),
            startup_warning,
        }))
    }

    /// Returns any non-fatal configuration warning captured during engine startup.
    pub fn startup_warning(&self) -> Option<String> {
        self.startup_warning.clone()
    }

    /// Returns the number of registered launcher plugins.
    pub fn plugin_count(&self) -> u32 {
        u32::try_from(self.registry.plugins().len()).unwrap_or(u32::MAX)
    }

    /// Queries matching plugins, ranks results via `nucleo-matcher`, and maps display metadata.
    pub async fn search(&self, query: String) -> Result<FfiSearchResponse, FfiError> {
        let mode_prefix = normalize_mode_prefix(self.registry.matched_prefix(&query));
        let registry = Arc::clone(&self.registry);

        let items = self
            .spawn_on_runtime(async move { registry.query_and_rank(&query).await })
            .await?;

        Ok(build_search_response(
            mode_prefix,
            items,
            self.registry.plugins().len(),
        ))
    }

    /// Executes an item, handling overview query prefill or delegating to the owning plugin.
    pub async fn execute(&self, item: FfiActionItem) -> Result<FfiExecutionOutcome, FfiError> {
        if item.id.starts_with("overview:") {
            let trimmed = item.payload.trim();
            if !trimmed.is_empty() {
                let query = if trimmed.eq_ignore_ascii_case("config") {
                    "config".to_string()
                } else {
                    format!("{trimmed} ")
                };
                return Ok(FfiExecutionOutcome::PrefillQuery { query });
            }
        }

        let core_item = self.to_core_action_item(&item)?;
        let registry = Arc::clone(&self.registry);

        let outcome = self
            .spawn_on_runtime(async move { registry.execute(&core_item).await })
            .await?;

        Ok(to_ffi_execution_outcome(outcome))
    }

    /// Fetches the contextual action menu (`Tab` / `Cmd+K`) for an item when supported.
    pub async fn secondary_actions(
        &self,
        item: FfiActionItem,
    ) -> Result<Option<FfiActionMenu>, FfiError> {
        if !item.has_secondary_actions || item.id.starts_with("overview:") {
            return Ok(None);
        }

        let core_item = self.to_core_action_item(&item)?;
        let registry = Arc::clone(&self.registry);

        let menu = self
            .spawn_on_runtime(async move { registry.secondary_actions(&core_item).await })
            .await?;

        Ok(menu.map(|(title, items)| to_ffi_action_menu(title, items)))
    }
}

impl DevSpotEngine {
    async fn spawn_on_runtime<T, F>(&self, fut: F) -> Result<T, FfiError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, PluginError>> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let handle = self.runtime.spawn(async move {
            let result = fut.await;
            let _ = tx.send(result);
        });
        let _guard = AbortOnDrop(handle);

        match rx.await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(FfiError::from(err)),
            Err(_) => Err(FfiError::Internal {
                message: "Background task cancelled before completion".to_string(),
            }),
        }
    }

    fn to_core_action_item(&self, item: &FfiActionItem) -> Result<ActionItem, FfiError> {
        let plugin =
            self.registry
                .plugin_by_id(&item.plugin_id)
                .ok_or_else(|| FfiError::InvalidInput {
                    message: format!("Unknown plugin id `{}`", item.plugin_id),
                })?;

        Ok(ActionItem {
            id: item.id.clone(),
            plugin_id: plugin.id(),
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
            badge: item.badge.clone(),
            payload: item.payload.clone(),
            score_hint: None,
            has_secondary_actions: item.has_secondary_actions,
        })
    }
}

fn build_default_registry(
    config_store: Arc<ConfigStore>,
    runner: Arc<TokioCommandRunner>,
) -> Result<PluginRegistry, FfiError> {
    let mut registry = PluginRegistry::new();
    registry.register(Arc::new(AppLauncherPlugin::new(
        Arc::clone(&config_store),
        runner.clone(),
    )))?;
    registry.register(Arc::new(FileSearchPlugin::new(
        Arc::clone(&config_store),
        runner.clone(),
    )))?;
    registry.register(Arc::new(RepoOpenerPlugin::new(
        Arc::clone(&config_store),
        runner.clone(),
    )))?;
    registry.register(Arc::new(DockerPlugin::new(
        Arc::clone(&config_store),
        runner.clone(),
    )))?;
    registry.register(Arc::new(ConfigPlugin::new(config_store, runner)))?;
    Ok(registry)
}

fn normalize_mode_prefix(prefix: Option<String>) -> Option<String> {
    prefix.map(|p| match p.as_str() {
        "dk" | "docker" => "docker".to_string(),
        _ => p,
    })
}

fn build_search_response(
    mode_prefix: Option<String>,
    items: Vec<ActionItem>,
    plugin_count: usize,
) -> FfiSearchResponse {
    let ffi_items: Vec<FfiActionItem> = items.into_iter().map(to_ffi_action_item).collect();

    if mode_prefix.as_deref() == Some("docker") {
        let count = ffi_items.len();
        let noun = if count == 1 {
            "container"
        } else {
            "containers"
        };
        return FfiSearchResponse {
            mode_prefix,
            mode_count_label: Some(format!("{count} {noun}")),
            items: ffi_items,
            footer_left: "Docker Engine".to_string(),
            footer_primary_label: "Toggle Start/Stop".to_string(),
            footer_secondary_label: Some("Container Actions".to_string()),
        };
    }

    let plugin_noun = if plugin_count == 1 {
        "plugin"
    } else {
        "plugins"
    };

    FfiSearchResponse {
        mode_prefix,
        mode_count_label: None,
        items: ffi_items,
        footer_left: format!("{plugin_count} {plugin_noun} ready"),
        footer_primary_label: "Open".to_string(),
        footer_secondary_label: Some("Actions".to_string()),
    }
}

fn to_ffi_execution_outcome(outcome: ExecutionOutcome) -> FfiExecutionOutcome {
    match outcome {
        ExecutionOutcome::CopyToClipboard {
            text,
            notice,
            hide_after,
        } => FfiExecutionOutcome::CopyToClipboard {
            text,
            notice,
            hide_after,
        },
        ExecutionOutcome::RunCommand {
            notice,
            refresh_query,
            hide_after,
        } => FfiExecutionOutcome::RunCommand {
            notice,
            refresh_query,
            hide_after,
        },
        ExecutionOutcome::ShowActions { title, items } => FfiExecutionOutcome::ShowActions {
            menu: to_ffi_action_menu(title, items),
        },
        ExecutionOutcome::HideWindow => FfiExecutionOutcome::HideWindow,
        ExecutionOutcome::Refresh => FfiExecutionOutcome::Refresh,
    }
}

fn to_ffi_action_menu(title: String, items: Vec<ActionItem>) -> FfiActionMenu {
    let mut ffi_items: Vec<FfiActionItem> = items.into_iter().map(to_ffi_action_item).collect();
    if let Some(first) = ffi_items.first_mut()
        && first.shortcut_hint.is_none()
    {
        first.shortcut_hint = Some("↵".to_string());
    }
    FfiActionMenu {
        title,
        items: ffi_items,
    }
}

fn to_ffi_action_item(item: ActionItem) -> FfiActionItem {
    if item.id.starts_with("overview:") {
        let (category, icon_hint) = match item.plugin_id {
            "repo_opener" => (FfiItemCategory::Repo, FfiIconHint::Folder),
            "app_launcher" => (FfiItemCategory::App, FfiIconHint::App),
            "file_search" => (FfiItemCategory::File, FfiIconHint::Document),
            "docker" => (FfiItemCategory::Docker, FfiIconHint::Docker),
            "config" => (FfiItemCategory::Config, FfiIconHint::Config),
            _ => (FfiItemCategory::Action, FfiIconHint::Play),
        };
        return FfiActionItem {
            id: item.id,
            plugin_id: item.plugin_id.to_string(),
            title: item.title,
            subtitle: item.subtitle,
            badge: None,
            payload: item.payload,
            has_secondary_actions: false,
            category,
            icon_hint,
            icon_path: None,
            status_dot: None,
            action_hint: None,
            shortcut_hint: None,
            is_destructive: false,
        };
    }

    match item.plugin_id {
        "app_launcher" => map_app_launcher_item(item),
        "file_search" => map_file_search_item(item),
        "repo_opener" => map_repo_opener_item(item),
        "docker" => map_docker_item(item),
        "config" => map_config_item(item),
        _ => FfiActionItem {
            id: item.id,
            plugin_id: item.plugin_id.to_string(),
            title: item.title,
            subtitle: item.subtitle,
            badge: item.badge,
            payload: item.payload,
            has_secondary_actions: item.has_secondary_actions,
            category: FfiItemCategory::Action,
            icon_hint: FfiIconHint::Play,
            icon_path: None,
            status_dot: None,
            action_hint: None,
            shortcut_hint: None,
            is_destructive: false,
        },
    }
}

fn map_app_launcher_item(item: ActionItem) -> FfiActionItem {
    let icon_path = if item.id.starts_with("app_launcher:app:") {
        Some(item.payload.clone())
    } else {
        None
    };

    let (category, icon_hint, badge, shortcut_hint) = match item.id.as_str() {
        "app_launcher:action:open" => (
            FfiItemCategory::Action,
            FfiIconHint::App,
            None,
            Some("↵".to_string()),
        ),
        "app_launcher:action:reveal" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Finder,
            None,
            Some("⌘⇧O".to_string()),
        ),
        "app_launcher:action:copy" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Copy,
            None,
            Some("⌘C".to_string()),
        ),
        _ => (FfiItemCategory::App, FfiIconHint::App, None, None),
    };

    FfiActionItem {
        id: item.id,
        plugin_id: item.plugin_id.to_string(),
        title: item.title,
        subtitle: item.subtitle,
        badge,
        payload: item.payload,
        has_secondary_actions: item.has_secondary_actions,
        category,
        icon_hint,
        icon_path,
        status_dot: None,
        action_hint: None,
        shortcut_hint,
        is_destructive: false,
    }
}

fn map_file_search_item(item: ActionItem) -> FfiActionItem {
    let icon_path = if item.id.starts_with("file_search:entry:") {
        Some(item.payload.clone())
    } else {
        None
    };

    let (category, icon_hint, badge, shortcut_hint) = match item.id.as_str() {
        "file_search:action:open" => (
            FfiItemCategory::Action,
            FfiIconHint::Document,
            None,
            Some("↵".to_string()),
        ),
        "file_search:action:terminal" => (
            FfiItemCategory::Action,
            FfiIconHint::Terminal,
            None,
            Some("⌘T".to_string()),
        ),
        "file_search:action:reveal" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Finder,
            None,
            Some("⌘⇧O".to_string()),
        ),
        "file_search:action:copy" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Copy,
            None,
            Some("⌘C".to_string()),
        ),
        _ => {
            let is_folder = item.badge.as_deref() == Some("FOLDER");
            let icon = if is_folder {
                FfiIconHint::Folder
            } else {
                FfiIconHint::Document
            };
            let badge = match item.badge.as_deref() {
                Some("FILE") | None => None,
                Some(_) => item.badge,
            };
            (FfiItemCategory::File, icon, badge, None)
        }
    };

    FfiActionItem {
        id: item.id,
        plugin_id: item.plugin_id.to_string(),
        title: item.title,
        subtitle: item.subtitle,
        badge,
        payload: item.payload,
        has_secondary_actions: item.has_secondary_actions,
        category,
        icon_hint,
        icon_path,
        status_dot: None,
        action_hint: None,
        shortcut_hint,
        is_destructive: false,
    }
}

fn map_repo_opener_item(item: ActionItem) -> FfiActionItem {
    if item.id.starts_with("repo_opener:action:editor:") {
        return FfiActionItem {
            id: item.id,
            plugin_id: item.plugin_id.to_string(),
            title: item.title,
            subtitle: item.subtitle,
            badge: None,
            payload: item.payload,
            has_secondary_actions: item.has_secondary_actions,
            category: FfiItemCategory::Action,
            icon_hint: FfiIconHint::Editor,
            icon_path: None,
            status_dot: None,
            action_hint: None,
            shortcut_hint: None,
            is_destructive: false,
        };
    }

    let (category, icon_hint, badge, subtitle, shortcut_hint) = match item.id.as_str() {
        "repo_opener:action:terminal" => (
            FfiItemCategory::Action,
            FfiIconHint::Terminal,
            None,
            item.subtitle,
            Some("⌘T".to_string()),
        ),
        "repo_opener:action:finder" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Finder,
            None,
            item.subtitle,
            Some("⌘⇧O".to_string()),
        ),
        "repo_opener:action:copy" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Copy,
            None,
            item.subtitle,
            Some("⌘C".to_string()),
        ),
        _ => {
            let clean_subtitle = item
                .subtitle
                .strip_suffix(REPO_SUBTITLE_SUFFIX)
                .unwrap_or(&item.subtitle)
                .to_string();
            (
                FfiItemCategory::Repo,
                FfiIconHint::Folder,
                item.badge,
                clean_subtitle,
                None,
            )
        }
    };

    FfiActionItem {
        id: item.id,
        plugin_id: item.plugin_id.to_string(),
        title: item.title,
        subtitle,
        badge,
        payload: item.payload,
        has_secondary_actions: item.has_secondary_actions,
        category,
        icon_hint,
        icon_path: None,
        status_dot: None,
        action_hint: None,
        shortcut_hint,
        is_destructive: false,
    }
}

fn map_docker_item(item: ActionItem) -> FfiActionItem {
    if item.id.starts_with("docker:container:") {
        let running = item.id.starts_with("docker:container:running:")
            || item
                .badge
                .as_deref()
                .is_some_and(|b| b.eq_ignore_ascii_case("RUNNING"));
        let short_id = item.payload.get(..12).unwrap_or(item.payload.as_str());
        let subtitle = format_docker_subtitle(&item.subtitle, short_id);

        return FfiActionItem {
            id: item.id,
            plugin_id: item.plugin_id.to_string(),
            title: item.title,
            subtitle,
            badge: Some(if running { "Running" } else { "Stopped" }.to_string()),
            payload: item.payload,
            has_secondary_actions: item.has_secondary_actions,
            category: FfiItemCategory::Docker,
            icon_hint: FfiIconHint::Docker,
            icon_path: None,
            status_dot: Some(if running {
                FfiStatusDot::Running
            } else {
                FfiStatusDot::Stopped
            }),
            action_hint: Some(if running { "↵ Stop" } else { "↵ Start" }.to_string()),
            shortcut_hint: None,
            is_destructive: false,
        };
    }

    let op = item
        .id
        .strip_prefix("docker:action:")
        .and_then(|rest| rest.split(':').next())
        .unwrap_or_default();

    let (category, icon_hint, shortcut_hint, is_destructive) = match op {
        "start" => (
            FfiItemCategory::Action,
            FfiIconHint::Play,
            Some("↵".to_string()),
            false,
        ),
        "stop" => (
            FfiItemCategory::Action,
            FfiIconHint::Stop,
            Some("↵".to_string()),
            false,
        ),
        "restart" => (
            FfiItemCategory::Action,
            FfiIconHint::Restart,
            Some("⌘R".to_string()),
            false,
        ),
        "logs" => (
            FfiItemCategory::Action,
            FfiIconHint::Logs,
            Some("⌘L".to_string()),
            false,
        ),
        "shell" => (
            FfiItemCategory::Action,
            FfiIconHint::Terminal,
            Some("⌘T".to_string()),
            false,
        ),
        "copy" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Copy,
            Some("⌘C".to_string()),
            false,
        ),
        "rm" => (
            FfiItemCategory::UtilityAction,
            FfiIconHint::Trash,
            Some("⌘⌫".to_string()),
            true,
        ),
        _ => (FfiItemCategory::Action, FfiIconHint::Docker, None, false),
    };

    FfiActionItem {
        id: item.id,
        plugin_id: item.plugin_id.to_string(),
        title: item.title,
        subtitle: item.subtitle,
        badge: None,
        payload: item.payload,
        has_secondary_actions: item.has_secondary_actions,
        category,
        icon_hint,
        icon_path: None,
        status_dot: None,
        action_hint: None,
        shortcut_hint,
        is_destructive,
    }
}

fn format_docker_subtitle(raw_subtitle: &str, short_id: &str) -> String {
    if short_id.is_empty() {
        return raw_subtitle.replace(" • ", " · ");
    }
    if let Some((image, rest)) = raw_subtitle.split_once(" • ") {
        let normalized_rest = rest.replace(" • ", " · ");
        format!("{image} · id: {short_id} · {normalized_rest}")
    } else if raw_subtitle.is_empty() {
        format!("id: {short_id}")
    } else {
        format!("{raw_subtitle} · id: {short_id}")
    }
}

fn map_config_item(item: ActionItem) -> FfiActionItem {
    let (icon_hint, badge) = match item.id.as_str() {
        "config:reload" => (FfiIconHint::Restart, Some("Reload".to_string())),
        "config:copy" => (FfiIconHint::Copy, Some("Copy".to_string())),
        _ => (FfiIconHint::Config, None),
    };

    FfiActionItem {
        id: item.id,
        plugin_id: item.plugin_id.to_string(),
        title: item.title,
        subtitle: item.subtitle,
        badge,
        payload: item.payload,
        has_secondary_actions: item.has_secondary_actions,
        category: FfiItemCategory::Config,
        icon_hint,
        icon_path: None,
        status_dot: None,
        action_hint: None,
        shortcut_hint: None,
        is_destructive: false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use anyhow::anyhow;
    use async_trait::async_trait;
    use tokio::sync::Notify;

    use super::*;
    use crate::core::command::{CommandOutput, CommandRunner};
    use crate::core::plugin::LauncherPlugin;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempTestDir {
        path: PathBuf,
    }

    impl TempTestDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("devspot-ffi-{label}-{nanos}-{seq}"));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct MockDockerRunner;

    #[async_trait]
    impl CommandRunner for MockDockerRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            if program == "docker" && args.first() == Some(&"ps") {
                return Ok(CommandOutput {
                    status_success: true,
                    stdout: b"\
aaaaaaaaaaaaaaaaaaaaaaaa\tpg-local\tpostgres:16\trunning\tUp 10m\t5432/tcp
bbbbbbbbbbbbbbbbbbbbbbbb\tredis-cache\tredis:7\texited\tExited (0) 1h ago\t
"
                    .to_vec(),
                    stderr: vec![],
                });
            }

            Ok(CommandOutput {
                status_success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }

        async fn spawn_detached(
            &self,
            _program: &str,
            _args: &[&str],
            _cwd: Option<&std::path::Path>,
        ) -> Result<(), PluginError> {
            Ok(())
        }
    }

    struct MockOutcomePlugin {
        id: &'static str,
        prefixes: &'static [&'static str],
        outcome: ExecutionOutcome,
    }

    #[async_trait]
    impl LauncherPlugin for MockOutcomePlugin {
        fn id(&self) -> &'static str {
            self.id
        }

        fn display_name(&self) -> &'static str {
            "Mock Outcome"
        }

        fn prefixes(&self) -> &'static [&'static str] {
            self.prefixes
        }

        fn matches(&self, query: &str) -> bool {
            let trimmed = query.trim();
            self.prefixes
                .iter()
                .any(|prefix| trimmed.eq_ignore_ascii_case(prefix))
        }

        async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
            Ok(vec![ActionItem {
                id: format!("{}:item:1", self.id),
                plugin_id: self.id,
                title: "Mock Item".to_string(),
                subtitle: "Mock subtitle".to_string(),
                badge: None,
                payload: "mock_payload".to_string(),
                score_hint: Some(100),
                has_secondary_actions: false,
            }])
        }

        async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
            Ok(self.outcome.clone())
        }
    }

    struct FailingPlugin {
        error_kind: &'static str,
    }

    #[async_trait]
    impl LauncherPlugin for FailingPlugin {
        fn id(&self) -> &'static str {
            "failing"
        }

        fn display_name(&self) -> &'static str {
            "Failing"
        }

        fn prefixes(&self) -> &'static [&'static str] {
            &["fail"]
        }

        fn matches(&self, query: &str) -> bool {
            query.trim().eq_ignore_ascii_case("fail")
        }

        async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
            Err(self.make_error())
        }

        async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
            Err(self.make_error())
        }
    }

    impl FailingPlugin {
        fn make_error(&self) -> PluginError {
            match self.error_kind {
                "invalid" => PluginError::InvalidInput("bad input".into()),
                "command" => PluginError::CommandFailed {
                    command: "docker".into(),
                    reason: "offline".into(),
                },
                "permission" => PluginError::PermissionDenied("denied".into()),
                "clipboard" => PluginError::Clipboard("pasteboard".into()),
                _ => PluginError::Internal(anyhow!("boom")),
            }
        }
    }

    fn test_engine_with_registry(
        registry: PluginRegistry,
        startup_warning: Option<String>,
    ) -> Arc<DevSpotEngine> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build runtime");

        Arc::new(DevSpotEngine {
            runtime,
            registry: Arc::new(registry),
            startup_warning,
        })
    }

    fn build_full_test_registry(
        store: Arc<ConfigStore>,
        runner: Arc<dyn CommandRunner>,
    ) -> PluginRegistry {
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(AppLauncherPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register app_launcher");
        registry
            .register(Arc::new(FileSearchPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register file_search");
        registry
            .register(Arc::new(RepoOpenerPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register repo_opener");
        registry
            .register(Arc::new(DockerPlugin::new(
                Arc::clone(&store),
                Arc::clone(&runner),
            )))
            .expect("register docker");
        registry
            .register(Arc::new(ConfigPlugin::new(store, runner)))
            .expect("register config");
        registry
    }

    fn test_engine_with_mock_docker() -> Arc<DevSpotEngine> {
        let store = Arc::new(ConfigStore::in_memory(DevSpotConfig::default()));
        let runner: Arc<dyn CommandRunner> = Arc::new(MockDockerRunner);
        let registry = build_full_test_registry(store, runner);
        test_engine_with_registry(registry, Some("test warning".to_string()))
    }

    fn make_ffi_item(plugin_id: &str, id: &str, payload: &str) -> FfiActionItem {
        FfiActionItem {
            id: id.to_string(),
            plugin_id: plugin_id.to_string(),
            title: "Title".to_string(),
            subtitle: "Subtitle".to_string(),
            badge: None,
            payload: payload.to_string(),
            has_secondary_actions: false,
            category: FfiItemCategory::Action,
            icon_hint: FfiIconHint::Play,
            icon_path: None,
            status_dot: None,
            action_hint: None,
            shortcut_hint: None,
            is_destructive: false,
        }
    }

    #[test]
    fn converts_all_plugin_errors_to_ffi_errors() {
        let invalid = FfiError::from(PluginError::InvalidInput("bad".into()));
        assert!(matches!(invalid, FfiError::InvalidInput { ref message } if message == "bad"));
        assert_eq!(invalid.to_string(), "Invalid input: bad");

        let cmd = FfiError::from(PluginError::CommandFailed {
            command: "docker".into(),
            reason: "offline".into(),
        });
        assert!(matches!(
            cmd,
            FfiError::CommandFailed {
                ref command,
                ref reason
            } if command == "docker" && reason == "offline"
        ));
        assert_eq!(cmd.to_string(), "Command `docker` failed: offline");

        let denied = FfiError::from(PluginError::PermissionDenied("denied".into()));
        assert!(
            matches!(denied, FfiError::PermissionDenied { ref message } if message == "denied")
        );
        assert_eq!(denied.to_string(), "Permission denied: denied");

        let clipboard = FfiError::from(PluginError::Clipboard("pasteboard".into()));
        assert!(
            matches!(clipboard, FfiError::Clipboard { ref message } if message == "pasteboard")
        );
        assert_eq!(clipboard.to_string(), "Clipboard error: pasteboard");

        let internal = FfiError::from(PluginError::Internal(anyhow!("boom")));
        assert!(matches!(internal, FfiError::Internal { ref message } if message == "boom"));
        assert_eq!(internal.to_string(), "boom");
    }

    #[test]
    fn engine_constructor_registers_five_plugins_and_exposes_startup_warning() {
        let engine = DevSpotEngine::new().expect("engine initializes");
        assert_eq!(engine.plugin_count(), 5);
        if let Some(warning) = engine.startup_warning() {
            assert!(!warning.trim().is_empty());
        }

        let no_warning_engine = test_engine_with_registry(PluginRegistry::new(), None);
        assert_eq!(no_warning_engine.startup_warning(), None);

        let warning_engine =
            test_engine_with_registry(PluginRegistry::new(), Some("invalid config.toml".into()));
        assert_eq!(
            warning_engine.startup_warning().as_deref(),
            Some("invalid config.toml")
        );
    }

    #[test]
    fn empty_and_whitespace_queries_return_overview_for_all_five_plugins() {
        let engine = test_engine_with_mock_docker();

        for query in ["", "   ", "\t\n  "] {
            let response =
                futures_block_on(engine.search(query.to_string())).expect("overview search");
            assert_eq!(response.mode_prefix, None);
            assert_eq!(response.mode_count_label, None);
            assert_eq!(response.footer_left, "5 plugins ready");
            assert_eq!(response.footer_primary_label, "Open");
            assert_eq!(response.footer_secondary_label.as_deref(), Some("Actions"));
            assert_eq!(response.items.len(), 5);

            let expected_plugins = [
                ("app_launcher", FfiItemCategory::App, FfiIconHint::App),
                ("file_search", FfiItemCategory::File, FfiIconHint::Document),
                ("repo_opener", FfiItemCategory::Repo, FfiIconHint::Folder),
                ("docker", FfiItemCategory::Docker, FfiIconHint::Docker),
                ("config", FfiItemCategory::Config, FfiIconHint::Config),
            ];

            for (plugin_id, expected_category, expected_icon) in expected_plugins {
                let matching: Vec<&FfiActionItem> = response
                    .items
                    .iter()
                    .filter(|item| item.plugin_id == plugin_id)
                    .collect();
                assert_eq!(
                    matching.len(),
                    1,
                    "overview for query {query:?} must include 1 hint for {plugin_id}"
                );
                for item in matching {
                    assert!(item.id.starts_with("overview:"));
                    assert_eq!(item.category, expected_category);
                    assert_eq!(item.icon_hint, expected_icon);
                    assert_eq!(item.icon_path, None);
                    assert_eq!(item.badge, None);
                    assert!(!item.has_secondary_actions);
                    assert_eq!(item.status_dot, None);
                    assert_eq!(item.action_hint, None);
                    assert_eq!(item.shortcut_hint, None);
                    assert!(!item.is_destructive);
                }
            }
        }
    }

    #[test]
    fn search_footer_uses_singular_plugin_label_when_one_plugin_registered() {
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(MockOutcomePlugin {
                id: "solo",
                prefixes: &["solo"],
                outcome: ExecutionOutcome::Refresh,
            }))
            .expect("register solo");
        let engine = test_engine_with_registry(registry, None);
        assert_eq!(engine.plugin_count(), 1);

        let resp = futures_block_on(engine.search(String::new())).expect("solo overview");
        assert_eq!(resp.footer_left, "1 plugin ready");
    }

    #[test]
    fn docker_mode_normalizes_prefix_formats_counts_and_container_fields() {
        let engine = test_engine_with_mock_docker();
        assert_eq!(engine.startup_warning().as_deref(), Some("test warning"));

        for query in ["docker", "DOCKER", "dk"] {
            let resp = futures_block_on(engine.search(query.to_string())).expect("docker search");
            assert_eq!(resp.mode_prefix.as_deref(), Some("docker"));
            assert_eq!(resp.mode_count_label.as_deref(), Some("2 containers"));
            assert_eq!(resp.footer_left, "Docker Engine");
            assert_eq!(resp.footer_primary_label, "Toggle Start/Stop");
            assert_eq!(
                resp.footer_secondary_label.as_deref(),
                Some("Container Actions")
            );
            assert_eq!(resp.items.len(), 2);

            let running = &resp.items[0];
            assert_eq!(running.category, FfiItemCategory::Docker);
            assert_eq!(running.icon_hint, FfiIconHint::Docker);
            assert_eq!(running.icon_path, None);
            assert_eq!(running.status_dot, Some(FfiStatusDot::Running));
            assert_eq!(running.badge.as_deref(), Some("Running"));
            assert_eq!(running.action_hint.as_deref(), Some("↵ Stop"));
            assert!(running.has_secondary_actions);
            assert!(!running.is_destructive);
            assert_eq!(
                running.subtitle,
                "postgres:16 · id: aaaaaaaaaaaa · Up 10m · 5432/tcp"
            );

            let stopped = &resp.items[1];
            assert_eq!(stopped.category, FfiItemCategory::Docker);
            assert_eq!(stopped.icon_hint, FfiIconHint::Docker);
            assert_eq!(stopped.icon_path, None);
            assert_eq!(stopped.status_dot, Some(FfiStatusDot::Stopped));
            assert_eq!(stopped.badge.as_deref(), Some("Stopped"));
            assert_eq!(stopped.action_hint.as_deref(), Some("↵ Start"));
            assert!(stopped.has_secondary_actions);
            assert_eq!(
                stopped.subtitle,
                "redis:7 · id: bbbbbbbbbbbb · Exited (0) 1h ago"
            );
        }

        let single = futures_block_on(engine.search("dk pg".to_string())).expect("dk pg");
        assert_eq!(single.mode_prefix.as_deref(), Some("docker"));
        assert_eq!(single.mode_count_label.as_deref(), Some("1 container"));
        assert_eq!(single.items.len(), 1);
        assert_eq!(single.items[0].title, "pg-local");
        assert_eq!(single.items[0].status_dot, Some(FfiStatusDot::Running));
        assert_eq!(single.items[0].action_hint.as_deref(), Some("↵ Stop"));

        let empty =
            futures_block_on(engine.search("dk nonexistent".to_string())).expect("dk empty");
        assert_eq!(empty.mode_prefix.as_deref(), Some("docker"));
        assert_eq!(empty.mode_count_label.as_deref(), Some("0 containers"));
        assert!(empty.items.is_empty());
    }

    #[test]
    fn execute_handles_overview_prefill_and_empty_payload_fallback() {
        let engine = test_engine_with_mock_docker();
        let overview = futures_block_on(engine.search(String::new())).expect("overview");

        let config_item = overview
            .items
            .iter()
            .find(|item| item.id == "overview:config:config")
            .expect("config overview")
            .clone();
        assert_eq!(
            futures_block_on(engine.execute(config_item)).expect("config prefill"),
            FfiExecutionOutcome::PrefillQuery {
                query: "config".to_string(),
            }
        );

        let mut config_upper = make_ffi_item("config", "overview:config:CONFIG", "  CONFIG  ");
        config_upper.category = FfiItemCategory::Config;
        assert_eq!(
            futures_block_on(engine.execute(config_upper)).expect("uppercase config prefill"),
            FfiExecutionOutcome::PrefillQuery {
                query: "config".to_string(),
            }
        );

        for (id, expected_query) in [
            ("overview:docker:docker", "docker "),
            ("overview:repo_opener:repo", "repo "),
            ("overview:app_launcher:app", "app "),
            ("overview:file_search:file", "file "),
        ] {
            let item = overview
                .items
                .iter()
                .find(|item| item.id == id)
                .expect("overview item")
                .clone();
            assert_eq!(
                futures_block_on(engine.execute(item)).expect("prefill execute"),
                FfiExecutionOutcome::PrefillQuery {
                    query: expected_query.to_string(),
                }
            );
        }

        // Empty payload on overview item does not prefill and safely checks plugin_id.
        let empty_overview = make_ffi_item("unknown_plugin", "overview:unknown", "   ");
        let err = futures_block_on(engine.execute(empty_overview))
            .expect_err("empty overview with unknown plugin should fail");
        assert!(matches!(err, FfiError::InvalidInput { .. }));
    }

    #[test]
    fn execute_maps_all_execution_outcomes_and_propagates_plugin_errors() {
        let tmp = TempTestDir::new("outcomes");
        let repo_dir = tmp.path.join("my-repo");
        std::fs::create_dir_all(repo_dir.join(".git")).expect("create .git");
        let cfg_path = tmp.path.join("config.toml");
        std::fs::write(&cfg_path, "max_scan_depth = 3\n").expect("write config.toml");

        let cfg = DevSpotConfig {
            project_roots: vec![tmp.path.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::new(cfg_path, cfg));
        let runner: Arc<dyn CommandRunner> = Arc::new(MockDockerRunner);
        let mut registry = build_full_test_registry(store, runner);
        registry
            .register(Arc::new(MockOutcomePlugin {
                id: "mock_hide",
                prefixes: &["mhide"],
                outcome: ExecutionOutcome::HideWindow,
            }))
            .expect("register mock_hide");
        registry
            .register(Arc::new(MockOutcomePlugin {
                id: "mock_refresh",
                prefixes: &["mrefresh"],
                outcome: ExecutionOutcome::Refresh,
            }))
            .expect("register mock_refresh");
        let engine = test_engine_with_registry(registry, None);

        // ShowActions from real RepoOpenerPlugin project execution
        let repo_search =
            futures_block_on(engine.search("repo my-repo".to_string())).expect("repo");
        assert_eq!(repo_search.items.len(), 1);
        let show_actions =
            futures_block_on(engine.execute(repo_search.items[0].clone())).expect("show actions");
        match show_actions {
            FfiExecutionOutcome::ShowActions { menu } => {
                assert_eq!(menu.title, "Actions for my-repo");
                assert!(!menu.items.is_empty());
                assert_eq!(menu.items[0].shortcut_hint.as_deref(), Some("↵"));
                assert!(
                    menu.items
                        .iter()
                        .any(|i| i.id == "repo_opener:action:terminal")
                );
            }
            other => panic!("expected ShowActions, got {other:?}"),
        }

        // CopyToClipboard from ConfigPlugin
        let cfg_search = futures_block_on(engine.search("config".to_string())).expect("config");
        let cfg_copy = cfg_search
            .items
            .iter()
            .find(|i| i.id == "config:copy")
            .expect("config:copy")
            .clone();
        assert_eq!(
            futures_block_on(engine.execute(cfg_copy)).expect("copy execute"),
            FfiExecutionOutcome::CopyToClipboard {
                text: tmp.path.join("config.toml").display().to_string(),
                notice: Some("Copied config path".to_string()),
                hide_after: true,
            }
        );

        // RunCommand from ConfigPlugin reload and DockerPlugin toggle
        let cfg_reload = cfg_search
            .items
            .iter()
            .find(|i| i.id == "config:reload")
            .expect("config:reload")
            .clone();
        assert_eq!(
            futures_block_on(engine.execute(cfg_reload)).expect("reload execute"),
            FfiExecutionOutcome::RunCommand {
                notice: Some("Reloaded config (rev 1)".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        let dk_search = futures_block_on(engine.search("dk pg".to_string())).expect("dk pg");
        assert_eq!(
            futures_block_on(engine.execute(dk_search.items[0].clone())).expect("docker toggle"),
            FfiExecutionOutcome::RunCommand {
                notice: Some("Stopped pg-local".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        // HideWindow & Refresh through engine.execute
        let hide_item = make_ffi_item("mock_hide", "mock_hide:item:1", "p");
        assert_eq!(
            futures_block_on(engine.execute(hide_item)).expect("hide"),
            FfiExecutionOutcome::HideWindow
        );

        let refresh_item = make_ffi_item("mock_refresh", "mock_refresh:item:1", "p");
        assert_eq!(
            futures_block_on(engine.execute(refresh_item)).expect("refresh"),
            FfiExecutionOutcome::Refresh
        );

        // Direct mapping assertions for to_ffi_execution_outcome
        assert_eq!(
            to_ffi_execution_outcome(ExecutionOutcome::CopyToClipboard {
                text: "abc".into(),
                notice: None,
                hide_after: false,
            }),
            FfiExecutionOutcome::CopyToClipboard {
                text: "abc".into(),
                notice: None,
                hide_after: false,
            }
        );
        assert_eq!(
            to_ffi_execution_outcome(ExecutionOutcome::RunCommand {
                notice: Some("ok".into()),
                refresh_query: false,
                hide_after: true,
            }),
            FfiExecutionOutcome::RunCommand {
                notice: Some("ok".into()),
                refresh_query: false,
                hide_after: true,
            }
        );
        assert_eq!(
            to_ffi_execution_outcome(ExecutionOutcome::HideWindow),
            FfiExecutionOutcome::HideWindow
        );
        assert_eq!(
            to_ffi_execution_outcome(ExecutionOutcome::Refresh),
            FfiExecutionOutcome::Refresh
        );

        // Propagated PluginError -> FfiError across all 5 variants
        for (kind, expected_check) in [
            (
                "invalid",
                Box::new(|e: &FfiError| matches!(e, FfiError::InvalidInput { .. }))
                    as Box<dyn Fn(&FfiError) -> bool>,
            ),
            (
                "command",
                Box::new(|e: &FfiError| matches!(e, FfiError::CommandFailed { .. })),
            ),
            (
                "permission",
                Box::new(|e: &FfiError| matches!(e, FfiError::PermissionDenied { .. })),
            ),
            (
                "clipboard",
                Box::new(|e: &FfiError| matches!(e, FfiError::Clipboard { .. })),
            ),
            (
                "internal",
                Box::new(|e: &FfiError| matches!(e, FfiError::Internal { .. })),
            ),
        ] {
            let mut reg = PluginRegistry::new();
            reg.register(Arc::new(FailingPlugin { error_kind: kind }))
                .expect("register failing");
            let err_engine = test_engine_with_registry(reg, None);
            let err = futures_block_on(err_engine.execute(make_ffi_item("failing", "f:1", "p")))
                .expect_err("expected plugin error");
            assert!(expected_check(&err), "unexpected error for {kind}: {err:?}");
        }
    }

    #[test]
    fn secondary_actions_handles_none_cases_and_all_supported_plugin_menus() {
        let tmp = TempTestDir::new("secondary");
        let apps_dir = tmp.path.join("Applications");
        let files_dir = tmp.path.join("Files");
        let repos_dir = tmp.path.join("Repos");
        std::fs::create_dir_all(apps_dir.join("Cursor.app").join("Contents")).expect("app bundle");
        std::fs::create_dir_all(&files_dir).expect("files dir");
        std::fs::write(files_dir.join("notes.md"), "# notes").expect("notes file");
        std::fs::create_dir_all(repos_dir.join("devspot").join(".git")).expect("repo git");

        let cfg = DevSpotConfig {
            app_roots: vec![apps_dir.to_string_lossy().to_string()],
            file_roots: vec![files_dir.to_string_lossy().to_string()],
            project_roots: vec![repos_dir.to_string_lossy().to_string()],
            ..DevSpotConfig::default()
        };
        let store = Arc::new(ConfigStore::in_memory(cfg));
        let runner: Arc<dyn CommandRunner> = Arc::new(MockDockerRunner);
        let engine = test_engine_with_registry(build_full_test_registry(store, runner), None);

        // 1. Returns Ok(None) when has_secondary_actions == false
        let mut no_secondary =
            make_ffi_item("docker", "docker:container:running:aaaaaaaaaaaa", "a");
        no_secondary.has_secondary_actions = false;
        assert_eq!(
            futures_block_on(engine.secondary_actions(no_secondary)).expect("none expected"),
            None
        );

        // 2. Returns Ok(None) for overview:* even if has_secondary_actions == true
        let mut overview_item = make_ffi_item("docker", "overview:docker:docker", "docker");
        overview_item.has_secondary_actions = true;
        assert_eq!(
            futures_block_on(engine.secondary_actions(overview_item)).expect("overview none"),
            None
        );

        // 3. Returns Ok(None) when plugin returns None (config)
        let mut cfg_item = make_ffi_item("config", "config:reload", "");
        cfg_item.has_secondary_actions = true;
        assert_eq!(
            futures_block_on(engine.secondary_actions(cfg_item)).expect("config none"),
            None
        );

        // 4. Returns Err(InvalidInput) when plugin_id is unknown and has_secondary_actions == true
        let mut bad_item = make_ffi_item("missing_plugin", "missing:1", "x");
        bad_item.has_secondary_actions = true;
        let bad_err = futures_block_on(engine.secondary_actions(bad_item))
            .expect_err("unknown plugin should error");
        assert!(matches!(bad_err, FfiError::InvalidInput { .. }));

        // 5. Project secondary actions (RepoOpenerPlugin)
        let repo_resp = futures_block_on(engine.search("repo devspot".to_string())).expect("repo");
        let repo_menu = futures_block_on(engine.secondary_actions(repo_resp.items[0].clone()))
            .expect("repo actions")
            .expect("repo menu");
        assert_eq!(repo_menu.title, "Actions for devspot");
        assert_eq!(repo_menu.items[0].shortcut_hint.as_deref(), Some("↵"));
        let repo_terminal = repo_menu
            .items
            .iter()
            .find(|i| i.id == "repo_opener:action:terminal")
            .expect("terminal action");
        assert_eq!(repo_terminal.category, FfiItemCategory::Action);
        assert_eq!(repo_terminal.icon_hint, FfiIconHint::Terminal);
        assert_eq!(repo_terminal.shortcut_hint.as_deref(), Some("⌘T"));
        assert!(!repo_terminal.is_destructive);

        let repo_finder = repo_menu
            .items
            .iter()
            .find(|i| i.id == "repo_opener:action:finder")
            .expect("finder action");
        assert_eq!(repo_finder.category, FfiItemCategory::UtilityAction);
        assert_eq!(repo_finder.icon_hint, FfiIconHint::Finder);
        assert_eq!(repo_finder.shortcut_hint.as_deref(), Some("⌘⇧O"));

        let repo_copy = repo_menu
            .items
            .iter()
            .find(|i| i.id == "repo_opener:action:copy")
            .expect("copy action");
        assert_eq!(repo_copy.category, FfiItemCategory::UtilityAction);
        assert_eq!(repo_copy.icon_hint, FfiIconHint::Copy);
        assert_eq!(repo_copy.shortcut_hint.as_deref(), Some("⌘C"));

        // 6. Docker secondary actions (running & stopped)
        let dk_resp = futures_block_on(engine.search("dk".to_string())).expect("dk");
        let running_menu = futures_block_on(engine.secondary_actions(dk_resp.items[0].clone()))
            .expect("running actions")
            .expect("running menu");
        assert_eq!(running_menu.title, "Actions for pg-local");
        assert_eq!(running_menu.items[0].category, FfiItemCategory::Action);
        assert_eq!(running_menu.items[0].icon_hint, FfiIconHint::Stop);
        assert_eq!(running_menu.items[0].shortcut_hint.as_deref(), Some("↵"));
        assert!(!running_menu.items[0].is_destructive);
        assert!(running_menu.items.iter().any(|i| {
            i.id.starts_with("docker:action:shell:")
                && i.category == FfiItemCategory::Action
                && i.icon_hint == FfiIconHint::Terminal
                && i.shortcut_hint.as_deref() == Some("⌘T")
                && !i.is_destructive
        }));
        assert!(
            !running_menu
                .items
                .iter()
                .any(|i| i.id.starts_with("docker:action:rm:"))
        );

        let stopped_menu = futures_block_on(engine.secondary_actions(dk_resp.items[1].clone()))
            .expect("stopped actions")
            .expect("stopped menu");
        assert_eq!(stopped_menu.title, "Actions for redis-cache");
        assert_eq!(stopped_menu.items[0].category, FfiItemCategory::Action);
        assert_eq!(stopped_menu.items[0].icon_hint, FfiIconHint::Play);
        assert_eq!(stopped_menu.items[0].shortcut_hint.as_deref(), Some("↵"));
        assert!(stopped_menu.items.iter().any(|i| {
            i.id.starts_with("docker:action:restart:")
                && i.category == FfiItemCategory::Action
                && i.icon_hint == FfiIconHint::Restart
                && i.shortcut_hint.as_deref() == Some("⌘R")
                && !i.is_destructive
        }));
        assert!(stopped_menu.items.iter().any(|i| {
            i.id.starts_with("docker:action:logs:")
                && i.category == FfiItemCategory::Action
                && i.icon_hint == FfiIconHint::Logs
                && i.shortcut_hint.as_deref() == Some("⌘L")
        }));
        assert!(
            !stopped_menu
                .items
                .iter()
                .any(|i| i.id.starts_with("docker:action:shell:"))
        );
        assert!(stopped_menu.items.iter().any(|i| {
            i.id.starts_with("docker:action:copy:")
                && i.category == FfiItemCategory::UtilityAction
                && i.icon_hint == FfiIconHint::Copy
                && i.shortcut_hint.as_deref() == Some("⌘C")
                && !i.is_destructive
        }));
        assert!(stopped_menu.items.iter().any(|i| {
            i.id.starts_with("docker:action:rm:")
                && i.category == FfiItemCategory::UtilityAction
                && i.icon_hint == FfiIconHint::Trash
                && i.shortcut_hint.as_deref() == Some("⌘⌫")
                && i.is_destructive
        }));

        // 7. App secondary actions (AppLauncherPlugin)
        let app_resp = futures_block_on(engine.search("app Cursor".to_string())).expect("app");
        assert_eq!(
            app_resp.items[0].icon_path.as_deref(),
            Some(app_resp.items[0].payload.as_str())
        );
        let app_menu = futures_block_on(engine.secondary_actions(app_resp.items[0].clone()))
            .expect("app actions")
            .expect("app menu");
        assert_eq!(app_menu.title, "Actions for Cursor");
        assert_eq!(app_menu.items.len(), 3);
        assert!(app_menu.items.iter().all(|i| i.icon_path.is_none()));
        assert_eq!(app_menu.items[0].id, "app_launcher:action:open");
        assert_eq!(app_menu.items[0].category, FfiItemCategory::Action);
        assert_eq!(app_menu.items[0].icon_hint, FfiIconHint::App);
        assert_eq!(app_menu.items[0].shortcut_hint.as_deref(), Some("↵"));
        assert_eq!(app_menu.items[1].id, "app_launcher:action:reveal");
        assert_eq!(app_menu.items[1].category, FfiItemCategory::UtilityAction);
        assert_eq!(app_menu.items[1].icon_hint, FfiIconHint::Finder);
        assert_eq!(app_menu.items[1].shortcut_hint.as_deref(), Some("⌘⇧O"));
        assert_eq!(app_menu.items[2].id, "app_launcher:action:copy");
        assert_eq!(app_menu.items[2].category, FfiItemCategory::UtilityAction);
        assert_eq!(app_menu.items[2].icon_hint, FfiIconHint::Copy);
        assert_eq!(app_menu.items[2].shortcut_hint.as_deref(), Some("⌘C"));
        assert!(app_menu.items.iter().all(|i| !i.is_destructive));

        // 8. File secondary actions (FileSearchPlugin)
        let file_resp = futures_block_on(engine.search("f notes".to_string())).expect("file");
        assert_eq!(
            file_resp.items[0].icon_path.as_deref(),
            Some(file_resp.items[0].payload.as_str())
        );
        let file_menu = futures_block_on(engine.secondary_actions(file_resp.items[0].clone()))
            .expect("file actions")
            .expect("file menu");
        assert_eq!(file_menu.title, "Actions for notes.md");
        assert_eq!(file_menu.items.len(), 4);
        assert!(file_menu.items.iter().all(|i| i.icon_path.is_none()));
        assert_eq!(file_menu.items[0].id, "file_search:action:open");
        assert_eq!(file_menu.items[0].category, FfiItemCategory::Action);
        assert_eq!(file_menu.items[0].icon_hint, FfiIconHint::Document);
        assert_eq!(file_menu.items[0].shortcut_hint.as_deref(), Some("↵"));
        assert_eq!(file_menu.items[1].id, "file_search:action:reveal");
        assert_eq!(file_menu.items[1].category, FfiItemCategory::UtilityAction);
        assert_eq!(file_menu.items[1].icon_hint, FfiIconHint::Finder);
        assert_eq!(file_menu.items[1].shortcut_hint.as_deref(), Some("⌘⇧O"));
        assert_eq!(file_menu.items[2].id, "file_search:action:terminal");
        assert_eq!(file_menu.items[2].category, FfiItemCategory::Action);
        assert_eq!(file_menu.items[2].icon_hint, FfiIconHint::Terminal);
        assert_eq!(file_menu.items[2].shortcut_hint.as_deref(), Some("⌘T"));
        assert_eq!(file_menu.items[3].id, "file_search:action:copy");
        assert_eq!(file_menu.items[3].category, FfiItemCategory::UtilityAction);
        assert_eq!(file_menu.items[3].icon_hint, FfiIconHint::Copy);
        assert_eq!(file_menu.items[3].shortcut_hint.as_deref(), Some("⌘C"));
        assert!(file_menu.items.iter().all(|i| !i.is_destructive));
    }

    #[test]
    fn maps_repo_app_file_docker_and_config_edge_cases_cleanly() {
        let repo = to_ffi_action_item(ActionItem {
            id: "repo_opener:project:0".to_string(),
            plugin_id: "repo_opener",
            title: "devspot".to_string(),
            subtitle: "~/Desktop/Projects/devspot • Enter or Tab for actions".to_string(),
            badge: Some("GIT".to_string()),
            payload: "/Users/beqa/Desktop/Projects/devspot".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        });
        assert_eq!(repo.category, FfiItemCategory::Repo);
        assert_eq!(repo.icon_hint, FfiIconHint::Folder);
        assert_eq!(repo.icon_path, None);
        assert_eq!(repo.subtitle, "~/Desktop/Projects/devspot");
        assert_eq!(repo.badge.as_deref(), Some("GIT"));

        let folder = to_ffi_action_item(ActionItem {
            id: "file_search:entry:/tmp/Docs".to_string(),
            plugin_id: "file_search",
            title: "Docs".to_string(),
            subtitle: "/tmp".to_string(),
            badge: Some("FOLDER".to_string()),
            payload: "/tmp/Docs".to_string(),
            score_hint: Some(75),
            has_secondary_actions: true,
        });
        assert_eq!(folder.category, FfiItemCategory::File);
        assert_eq!(folder.icon_hint, FfiIconHint::Folder);
        assert_eq!(folder.icon_path.as_deref(), Some("/tmp/Docs"));
        assert_eq!(folder.badge.as_deref(), Some("FOLDER"));

        let plain_file = to_ffi_action_item(ActionItem {
            id: "file_search:entry:/tmp/README".to_string(),
            plugin_id: "file_search",
            title: "README".to_string(),
            subtitle: "/tmp".to_string(),
            badge: Some("FILE".to_string()),
            payload: "/tmp/README".to_string(),
            score_hint: Some(75),
            has_secondary_actions: true,
        });
        assert_eq!(plain_file.category, FfiItemCategory::File);
        assert_eq!(plain_file.icon_hint, FfiIconHint::Document);
        assert_eq!(plain_file.icon_path.as_deref(), Some("/tmp/README"));
        assert_eq!(plain_file.badge, None);

        let app = to_ffi_action_item(ActionItem {
            id: "app_launcher:app:/Applications/Cursor.app".to_string(),
            plugin_id: "app_launcher",
            title: "Cursor".to_string(),
            subtitle: "/Applications/Cursor.app".to_string(),
            badge: Some("APP".to_string()),
            payload: "/Applications/Cursor.app".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        });
        assert_eq!(app.category, FfiItemCategory::App);
        assert_eq!(app.icon_hint, FfiIconHint::App);
        assert_eq!(app.icon_path.as_deref(), Some("/Applications/Cursor.app"));
        assert_eq!(app.badge, None);

        let cfg_reload = to_ffi_action_item(ActionItem {
            id: "config:reload".to_string(),
            plugin_id: "config",
            title: "Reload Config".to_string(),
            subtitle: "Re-read config.toml".to_string(),
            badge: Some("RELOAD".to_string()),
            payload: "/tmp/config.toml".to_string(),
            score_hint: Some(95),
            has_secondary_actions: false,
        });
        assert_eq!(cfg_reload.category, FfiItemCategory::Config);
        assert_eq!(cfg_reload.icon_hint, FfiIconHint::Restart);
        assert_eq!(cfg_reload.icon_path, None);
        assert_eq!(cfg_reload.badge.as_deref(), Some("Reload"));

        // Non-ASCII / short payload edge cases in docker subtitle formatting
        assert_eq!(
            format_docker_subtitle("alpine • Up 1m", ""),
            "alpine · Up 1m"
        );
        assert_eq!(format_docker_subtitle("", "abc123"), "id: abc123");
        assert_eq!(
            format_docker_subtitle("alpine", "abc123"),
            "alpine · id: abc123"
        );
        let non_ascii_docker = to_ffi_action_item(ActionItem {
            id: "docker:container:stopped:nonascii".to_string(),
            plugin_id: "docker",
            title: "utf8".to_string(),
            subtitle: "busybox".to_string(),
            badge: Some("EXITED".to_string()),
            payload: "aéééééé".to_string(),
            score_hint: None,
            has_secondary_actions: true,
        });
        assert_eq!(non_ascii_docker.subtitle, "busybox · id: aéééééé");

        // Preserves existing shortcut_hint on first menu item if already set
        let preserved_menu = to_ffi_action_menu(
            "Menu".to_string(),
            vec![ActionItem {
                id: "repo_opener:action:terminal".to_string(),
                plugin_id: "repo_opener",
                title: "Open in Terminal".to_string(),
                subtitle: "/tmp".to_string(),
                badge: None,
                payload: "/tmp".to_string(),
                score_hint: None,
                has_secondary_actions: false,
            }],
        );
        assert_eq!(preserved_menu.items[0].shortcut_hint.as_deref(), Some("⌘T"));
    }

    #[test]
    fn rejects_unknown_plugin_id_without_leaking() {
        let engine = test_engine_with_mock_docker();
        let bad = make_ffi_item("nonexistent_plugin", "missing:1", "");

        let err = futures_block_on(engine.execute(bad)).expect_err("unknown plugin must error");
        assert!(matches!(err, FfiError::InvalidInput { .. }));
    }

    #[test]
    fn concurrent_async_calls_across_non_tokio_threads_never_require_thread_local_reactor() {
        let tmp = TempTestDir::new("concurrent");
        let cfg_path = tmp.path.join("config.toml");
        std::fs::write(&cfg_path, "max_scan_depth = 3\n").expect("write config.toml");
        let store = Arc::new(ConfigStore::new(cfg_path, DevSpotConfig::default()));
        let runner: Arc<dyn CommandRunner> = Arc::new(MockDockerRunner);
        let engine = test_engine_with_registry(build_full_test_registry(store, runner), None);

        let handles: Vec<_> = (0..8)
            .map(|worker_id| {
                let engine = Arc::clone(&engine);
                std::thread::spawn(move || {
                    for iter in 0..4 {
                        let overview = futures_block_on(engine.search(String::new()))
                            .expect("concurrent overview search");
                        assert_eq!(overview.footer_left, "5 plugins ready");

                        let dk = futures_block_on(engine.search("dk pg".to_string()))
                            .expect("concurrent docker search");
                        assert_eq!(dk.mode_prefix.as_deref(), Some("docker"));
                        assert_eq!(dk.items.len(), 1);

                        let menu = futures_block_on(engine.secondary_actions(dk.items[0].clone()))
                            .expect("concurrent secondary_actions")
                            .expect("docker menu");
                        assert_eq!(menu.title, "Actions for pg-local");

                        let cfg = futures_block_on(engine.search("config".to_string()))
                            .expect("concurrent config search");
                        let copy_item = cfg
                            .items
                            .iter()
                            .find(|i| i.id == "config:copy")
                            .expect("config:copy")
                            .clone();
                        let copy_out = futures_block_on(engine.execute(copy_item))
                            .expect("concurrent execute copy");
                        assert!(matches!(
                            copy_out,
                            FfiExecutionOutcome::CopyToClipboard { .. }
                        ));

                        let docker_overview = overview
                            .items
                            .iter()
                            .find(|i| i.id == "overview:docker:docker")
                            .expect("docker overview")
                            .clone();
                        let prefill = futures_block_on(engine.execute(docker_overview))
                            .expect("concurrent overview execute");
                        assert_eq!(
                            prefill,
                            FfiExecutionOutcome::PrefillQuery {
                                query: "docker ".to_string(),
                            },
                            "worker {worker_id} iter {iter}"
                        );
                    }
                })
            })
            .collect();

        for handle in handles {
            handle
                .join()
                .expect("worker thread completed without panic");
        }
    }

    #[test]
    fn dropping_in_flight_ffi_future_aborts_background_tokio_task() {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        struct SlowCancelPlugin {
            started: Arc<Notify>,
            dropped: Arc<AtomicBool>,
        }

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        #[async_trait]
        impl LauncherPlugin for SlowCancelPlugin {
            fn id(&self) -> &'static str {
                "slow"
            }

            fn display_name(&self) -> &'static str {
                "Slow"
            }

            fn prefixes(&self) -> &'static [&'static str] {
                &["slow"]
            }

            fn matches(&self, query: &str) -> bool {
                query.trim().eq_ignore_ascii_case("slow")
            }

            async fn query(&self, _query: &str) -> Result<Vec<ActionItem>, PluginError> {
                let _flag = DropFlag(Arc::clone(&self.dropped));
                self.started.notify_one();
                std::future::pending::<()>().await;
                Ok(Vec::new())
            }

            async fn execute(&self, _item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
                Ok(ExecutionOutcome::Refresh)
            }
        }

        let started = Arc::new(Notify::new());
        let dropped = Arc::new(AtomicBool::new(false));
        let mut registry = PluginRegistry::new();
        registry
            .register(Arc::new(SlowCancelPlugin {
                started: Arc::clone(&started),
                dropped: Arc::clone(&dropped),
            }))
            .expect("register slow");
        let engine = test_engine_with_registry(registry, None);

        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);

        {
            let mut fut = pin!(engine.search("slow".to_string()));
            assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
            engine.runtime.block_on(started.notified());
        }

        // Wait briefly for the aborted Tokio task to unwind and flip `dropped`.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !dropped.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            dropped.load(Ordering::SeqCst),
            "AbortOnDrop should cancel spawned Tokio task when FFI future is dropped"
        );
    }

    /// Minimal single-future executor verifying `DevSpotEngine` async methods work with zero Tokio thread-local reactor.
    fn futures_block_on<F: Future>(fut: F) -> F::Output {
        use std::pin::pin;
        use std::sync::{Condvar, Mutex};
        use std::task::{Context, Poll, Wake, Waker};

        struct Signal {
            ready: Mutex<bool>,
            cv: Condvar,
        }

        impl Wake for Signal {
            fn wake(self: Arc<Self>) {
                let mut guard = self.ready.lock().expect("lock");
                *guard = true;
                self.cv.notify_one();
            }
        }

        let signal = Arc::new(Signal {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        });
        let waker = Waker::from(Arc::clone(&signal));
        let mut cx = Context::from_waker(&waker);
        let mut pinned = pin!(fut);

        loop {
            match pinned.as_mut().poll(&mut cx) {
                Poll::Ready(out) => return out,
                Poll::Pending => {
                    let mut guard = signal.ready.lock().expect("lock");
                    while !*guard {
                        guard = signal.cv.wait(guard).expect("wait");
                    }
                    *guard = false;
                }
            }
        }
    }
}
