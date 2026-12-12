use async_trait::async_trait;
use thiserror::Error;

/// Errors returned by plugins and the plugin registry.
#[derive(Debug, Error)]
pub enum PluginError {
    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Command `{command}` failed: {reason}")]
    CommandFailed { command: String, reason: String },

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Clipboard error: {0}")]
    Clipboard(String),

    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// A single actionable result row displayed in the spotlight list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionItem {
    pub id: String,
    pub plugin_id: &'static str,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<String>,
    pub payload: String,
    pub score_hint: Option<u32>,
    pub has_secondary_actions: bool,
}

/// Outcome returned after executing an `ActionItem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionOutcome {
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
        title: String,
        items: Vec<ActionItem>,
    },
    HideWindow,
    Refresh,
}

/// Shared interface implemented by every isolated launcher plugin.
#[async_trait]
pub trait LauncherPlugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn prefixes(&self) -> &'static [&'static str];
    fn matches(&self, query: &str) -> bool;
    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError>;
    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError>;

    /// Optional `(prefix_payload, title, subtitle)` overview rows shown when query is empty or fuzzy-searched.
    fn overview_hints(&self) -> Vec<(String, String, String)> {
        Vec::new()
    }

    /// Optional contextual action menu (`Tab` / `Cmd+K`) for an `ActionItem` with `has_secondary_actions == true`.
    async fn secondary_actions(
        &self,
        _item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        Ok(None)
    }
}
