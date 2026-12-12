use std::sync::Arc;

use async_trait::async_trait;

use crate::core::command::CommandRunner;
use crate::core::config::ConfigStore;
use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};

/// Plugin providing the `config` command to open, reload, or copy `config.toml`.
pub struct ConfigPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
}

impl ConfigPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self { config, runner }
    }
}

fn is_config_query(query: &str) -> bool {
    let Some(first_token) = query.split_whitespace().next() else {
        return false;
    };
    first_token.eq_ignore_ascii_case("config")
}

#[async_trait]
impl LauncherPlugin for ConfigPlugin {
    fn id(&self) -> &'static str {
        "config"
    }

    fn display_name(&self) -> &'static str {
        "Config"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["config"]
    }

    fn matches(&self, query: &str) -> bool {
        is_config_query(query)
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![(
            "config".to_string(),
            "config".to_string(),
            "Edit or reload config.toml".to_string(),
        )]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        if !self.matches(query) {
            return Ok(Vec::new());
        }

        let path_display = self.config.path().display().to_string();
        Ok(vec![
            ActionItem {
                id: "config:open".to_string(),
                plugin_id: self.id(),
                title: "Open Config File".to_string(),
                subtitle: path_display.clone(),
                badge: Some("CONFIG".to_string()),
                payload: path_display.clone(),
                score_hint: Some(100),
                has_secondary_actions: false,
            },
            ActionItem {
                id: "config:reload".to_string(),
                plugin_id: self.id(),
                title: "Reload Config".to_string(),
                subtitle: "Re-read config.toml and invalidate cached plugin state".to_string(),
                badge: Some("RELOAD".to_string()),
                payload: path_display.clone(),
                score_hint: Some(95),
                has_secondary_actions: false,
            },
            ActionItem {
                id: "config:copy".to_string(),
                plugin_id: self.id(),
                title: "Copy Config Path".to_string(),
                subtitle: path_display.clone(),
                badge: Some("COPY".to_string()),
                payload: path_display,
                score_hint: Some(90),
                has_secondary_actions: false,
            },
        ])
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        match item.id.as_str() {
            "config:open" => {
                let path = self.config.ensure_config_file().await?;
                let path_str = path.to_string_lossy().to_string();
                self.runner
                    .spawn_detached("open", &[&path_str], None)
                    .await?;
                Ok(ExecutionOutcome::RunCommand {
                    notice: Some(format!("Opened {}", path.display())),
                    refresh_query: false,
                    hide_after: true,
                })
            }
            "config:reload" => {
                let rev = self.config.reload().await?;
                Ok(ExecutionOutcome::RunCommand {
                    notice: Some(format!("Reloaded config (rev {rev})")),
                    refresh_query: true,
                    hide_after: false,
                })
            }
            "config:copy" => Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied config path".to_string()),
                hide_after: true,
            }),
            _ => Err(PluginError::InvalidInput(format!(
                "Unsupported config item `{}`",
                item.id
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::core::command::CommandOutput;
    use crate::core::config::DevSpotConfig;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-cfg-plugin-{name}-{nanos}-{seq}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    type RecordedCall = (String, Vec<String>, Option<PathBuf>);

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<RecordedCall>>,
    }

    impl RecordingRunner {
        fn calls(&self) -> Vec<RecordedCall> {
            self.calls.lock().expect("lock").clone()
        }
    }

    #[async_trait]
    impl CommandRunner for RecordingRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            self.run_in_dir(program, args, None).await
        }

        async fn run_in_dir(
            &self,
            program: &str,
            args: &[&str],
            cwd: Option<&Path>,
        ) -> Result<CommandOutput, PluginError> {
            self.calls.lock().expect("lock").push((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
                cwd.map(Path::to_path_buf),
            ));
            Ok(CommandOutput {
                status_success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn matches_and_query_handle_config_prefix_and_non_matching_queries() {
        let store = Arc::new(ConfigStore::in_memory(DevSpotConfig::default()));
        let plugin = ConfigPlugin::new(store, Arc::new(RecordingRunner::default()));

        assert!(plugin.matches("config"));
        assert!(plugin.matches("  CONFIG  "));
        assert!(plugin.matches("config reload"));
        assert!(!plugin.matches(""));
        assert!(!plugin.matches("cfg"));
        assert!(!plugin.matches("configure"));

        assert!(plugin.query("cfg").await.expect("non-match").is_empty());

        let items = plugin.query("config").await.expect("config query");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "config:open");
        assert_eq!(items[1].id, "config:reload");
        assert_eq!(items[2].id, "config:copy");
    }

    #[tokio::test]
    async fn execute_handles_open_reload_malformed_copy_and_invalid_id() {
        let dir = unique_temp_dir("exec");
        let cfg_path = dir.join("config.toml");
        let store = Arc::new(ConfigStore::new(cfg_path.clone(), DevSpotConfig::default()));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = ConfigPlugin::new(Arc::clone(&store), runner.clone());

        let items = plugin.query("config").await.expect("config query");

        let open_res = plugin.execute(&items[0]).await.expect("open config");
        assert!(matches!(
            open_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));
        assert!(cfg_path.exists());

        std::fs::write(&cfg_path, "max_scan_depth = 6\nfile_max_depth = 5\n")
            .expect("update config");
        let reload_res = plugin.execute(&items[1]).await.expect("reload config");
        assert_eq!(
            reload_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Reloaded config (rev 1)".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );
        assert_eq!(store.config().max_scan_depth, 6);
        assert_eq!(store.config().file_max_depth, 5);

        std::fs::write(&cfg_path, "max_scan_depth = [broken").expect("write malformed");
        let reload_err = plugin
            .execute(&items[1])
            .await
            .expect_err("malformed reload errors");
        assert!(matches!(reload_err, PluginError::InvalidInput(_)));
        assert_eq!(store.revision(), 1);
        assert_eq!(store.config().max_scan_depth, 6);

        let copy_res = plugin.execute(&items[2]).await.expect("copy config path");
        assert_eq!(
            copy_res,
            ExecutionOutcome::CopyToClipboard {
                text: cfg_path.display().to_string(),
                notice: Some("Copied config path".to_string()),
                hide_after: true,
            }
        );

        let bad_err = plugin
            .execute(&ActionItem {
                id: "config:unknown".to_string(),
                plugin_id: "config",
                title: "Bad".to_string(),
                subtitle: String::new(),
                badge: None,
                payload: String::new(),
                score_hint: None,
                has_secondary_actions: false,
            })
            .await
            .expect_err("unsupported id must error");
        assert!(matches!(bad_err, PluginError::InvalidInput(_)));

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![(
                "open".to_string(),
                vec![cfg_path.to_string_lossy().to_string()],
                None
            )]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
