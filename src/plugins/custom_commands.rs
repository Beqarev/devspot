use std::sync::Arc;

use async_trait::async_trait;

use crate::core::command::CommandRunner;
use crate::core::config::{ConfigStore, CustomCommandConfig, CustomCommandKind, expand_tilde};
use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};
use crate::core::terminal;

/// Plugin providing `cmd`, `config`, and user-defined 1-word triggers from `config.toml`.
pub struct CustomCommandsPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
}

impl CustomCommandsPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self { config, runner }
    }

    fn command_to_item(
        &self,
        idx: usize,
        cmd: &CustomCommandConfig,
        score_hint: u32,
    ) -> ActionItem {
        let badge = match cmd.kind {
            CustomCommandKind::Url => "URL",
            CustomCommandKind::App => "APP",
            CustomCommandKind::Shell => {
                if cmd.in_terminal {
                    "TERM"
                } else {
                    "SHELL"
                }
            }
        };
        let subtitle = cmd
            .subtitle
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&cmd.target)
            .to_string();

        ActionItem {
            id: format!("custom_commands:run:{idx}"),
            plugin_id: self.id(),
            title: format!("{} — {}", cmd.trigger, cmd.title),
            subtitle,
            badge: Some(badge.to_string()),
            payload: cmd.trigger.clone(),
            score_hint: Some(score_hint),
            has_secondary_actions: false,
        }
    }
}

fn split_first_token(query: &str) -> Option<(&str, &str)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split_idx = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    Some((&trimmed[..split_idx], trimmed[split_idx..].trim()))
}

#[async_trait]
impl LauncherPlugin for CustomCommandsPlugin {
    fn id(&self) -> &'static str {
        "custom_commands"
    }

    fn display_name(&self) -> &'static str {
        "Custom Commands"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["cmd", "config"]
    }

    fn matches(&self, query: &str) -> bool {
        let Some((token, _)) = split_first_token(query) else {
            return false;
        };
        if token.eq_ignore_ascii_case("cmd") || token.eq_ignore_ascii_case("config") {
            return true;
        }
        self.config.with_config(|cfg| {
            cfg.commands
                .iter()
                .any(|cmd| cmd.trigger.trim().eq_ignore_ascii_case(token))
        })
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        let mut hints = vec![
            (
                "cmd".to_string(),
                "cmd [filter]".to_string(),
                "List and run custom commands from ~/.config/devspot/config.toml".to_string(),
            ),
            (
                "config".to_string(),
                "config".to_string(),
                "Open, reload, or copy path for ~/.config/devspot/config.toml".to_string(),
            ),
        ];

        self.config.with_config(|cfg| {
            for cmd in &cfg.commands {
                let trigger = cmd.trigger.trim();
                if trigger.is_empty() {
                    continue;
                }
                let subtitle = cmd
                    .subtitle
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&cmd.target)
                    .to_string();
                hints.push((
                    trigger.to_string(),
                    format!("{trigger} — {}", cmd.title),
                    subtitle,
                ));
            }
        });

        hints
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let Some((token, remainder)) = split_first_token(query) else {
            return Ok(Vec::new());
        };

        if token.eq_ignore_ascii_case("config") {
            let path_display = self.config.path().display().to_string();
            return Ok(vec![
                ActionItem {
                    id: "custom_commands:config:open".to_string(),
                    plugin_id: self.id(),
                    title: "Open Config File".to_string(),
                    subtitle: path_display.clone(),
                    badge: Some("CONFIG".to_string()),
                    payload: path_display.clone(),
                    score_hint: Some(100),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "custom_commands:config:reload".to_string(),
                    plugin_id: self.id(),
                    title: "Reload Config".to_string(),
                    subtitle: "Re-read config.toml and invalidate cached plugin state".to_string(),
                    badge: Some("RELOAD".to_string()),
                    payload: path_display.clone(),
                    score_hint: Some(95),
                    has_secondary_actions: false,
                },
                ActionItem {
                    id: "custom_commands:config:copy".to_string(),
                    plugin_id: self.id(),
                    title: "Copy Config Path".to_string(),
                    subtitle: path_display.clone(),
                    badge: Some("COPY".to_string()),
                    payload: path_display,
                    score_hint: Some(90),
                    has_secondary_actions: false,
                },
            ]);
        }

        let commands = self.config.with_config(|cfg| cfg.commands.clone());

        if token.eq_ignore_ascii_case("cmd") {
            if commands.is_empty() {
                return Ok(vec![ActionItem {
                    id: "custom_commands:hint:empty".to_string(),
                    plugin_id: self.id(),
                    title: "No custom commands configured".to_string(),
                    subtitle: "Run `config` to create or open ~/.config/devspot/config.toml"
                        .to_string(),
                    badge: Some("CMD".to_string()),
                    payload: String::new(),
                    score_hint: Some(50),
                    has_secondary_actions: false,
                }]);
            }

            let filter = remainder.to_ascii_lowercase();
            let items = commands
                .iter()
                .enumerate()
                .filter(|(_, cmd)| {
                    if filter.is_empty() {
                        return true;
                    }
                    cmd.trigger.to_ascii_lowercase().contains(&filter)
                        || cmd.title.to_ascii_lowercase().contains(&filter)
                        || cmd
                            .subtitle
                            .as_deref()
                            .is_some_and(|s| s.to_ascii_lowercase().contains(&filter))
                        || cmd.target.to_ascii_lowercase().contains(&filter)
                })
                .map(|(idx, cmd)| self.command_to_item(idx, cmd, 90))
                .collect();

            return Ok(items);
        }

        if remainder.is_empty() {
            let items = commands
                .iter()
                .enumerate()
                .filter(|(_, cmd)| cmd.trigger.trim().eq_ignore_ascii_case(token))
                .map(|(idx, cmd)| self.command_to_item(idx, cmd, 100))
                .collect();
            return Ok(items);
        }

        Ok(Vec::new())
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        if item.id == "custom_commands:hint:empty" {
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(item.subtitle.clone()),
                refresh_query: false,
                hide_after: false,
            });
        }

        if item.id == "custom_commands:config:open" {
            let path = self.config.ensure_config_file().await?;
            let path_str = path.to_string_lossy().to_string();
            self.runner
                .spawn_detached("open", &[&path_str], None)
                .await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Opened {}", path.display())),
                refresh_query: false,
                hide_after: true,
            });
        }

        if item.id == "custom_commands:config:reload" {
            let rev = self.config.reload().await?;
            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!("Reloaded config (rev {rev})")),
                refresh_query: true,
                hide_after: false,
            });
        }

        if item.id == "custom_commands:config:copy" {
            return Ok(ExecutionOutcome::CopyToClipboard {
                text: item.payload.clone(),
                notice: Some("Copied config path".to_string()),
                hide_after: true,
            });
        }

        if let Some(idx_str) = item.id.strip_prefix("custom_commands:run:") {
            let idx = idx_str.parse::<usize>().map_err(|_| {
                PluginError::InvalidInput(format!("Invalid custom command id `{}`", item.id))
            })?;
            let (terminal, cmd) = self.config.with_config(|cfg| {
                let cmd = cfg
                    .commands
                    .get(idx)
                    .filter(|c| c.trigger == item.payload)
                    .cloned()
                    .or_else(|| {
                        cfg.commands
                            .iter()
                            .find(|c| c.trigger == item.payload)
                            .cloned()
                    });
                (cfg.terminal, cmd)
            });
            let cmd = cmd.ok_or_else(|| {
                PluginError::InvalidInput(format!(
                    "Custom command `{}` is no longer configured",
                    item.payload
                ))
            })?;

            let target = cmd.target.trim();
            match cmd.kind {
                CustomCommandKind::Url => {
                    if target.is_empty()
                        || target.starts_with('-')
                        || target.chars().any(char::is_whitespace)
                    {
                        return Err(PluginError::InvalidInput(format!(
                            "Invalid URL target `{target}` for `{}`",
                            cmd.trigger
                        )));
                    }
                    self.runner.spawn_detached("open", &[target], None).await?;
                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("Opened {}", cmd.title)),
                        refresh_query: false,
                        hide_after: true,
                    });
                }
                CustomCommandKind::App => {
                    if target.is_empty() || target.starts_with('-') {
                        return Err(PluginError::InvalidInput(format!(
                            "Invalid app target `{target}` for `{}`",
                            cmd.trigger
                        )));
                    }
                    self.runner
                        .spawn_detached("open", &["-a", target], None)
                        .await?;
                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("Launched {}", cmd.title)),
                        refresh_query: false,
                        hide_after: true,
                    });
                }
                CustomCommandKind::Shell => {
                    if target.is_empty() {
                        return Err(PluginError::InvalidInput(format!(
                            "Shell target cannot be empty for `{}`",
                            cmd.trigger
                        )));
                    }
                    let cwd = cmd
                        .cwd
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(expand_tilde);

                    if cmd.in_terminal {
                        terminal::run_interactive_command(
                            self.runner.as_ref(),
                            terminal,
                            target,
                            cwd.as_deref(),
                        )
                        .await?;
                    } else {
                        self.runner
                            .spawn_detached("sh", &["-c", target], cwd.as_deref())
                            .await?;
                    }

                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("Ran {}", cmd.title)),
                        refresh_query: false,
                        hide_after: true,
                    });
                }
            }
        }

        Err(PluginError::InvalidInput(format!(
            "Unsupported custom_commands item `{}`",
            item.id
        )))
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
    use crate::core::terminal::TerminalApp;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("devspot-cmd-{name}-{nanos}-{seq}"));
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
    async fn direct_triggers_cmd_filter_and_execution_work() {
        let cfg = DevSpotConfig {
            terminal: TerminalApp::ITerm,
            commands: vec![
                CustomCommandConfig {
                    trigger: "gh".to_string(),
                    title: "Open GitHub".to_string(),
                    subtitle: None,
                    kind: CustomCommandKind::Url,
                    target: "https://github.com".to_string(),
                    in_terminal: false,
                    cwd: None,
                },
                CustomCommandConfig {
                    trigger: "notes".to_string(),
                    title: "Open Notes".to_string(),
                    subtitle: Some("Apple Notes".to_string()),
                    kind: CustomCommandKind::App,
                    target: "Notes".to_string(),
                    in_terminal: false,
                    cwd: None,
                },
                CustomCommandConfig {
                    trigger: "logs".to_string(),
                    title: "Tail Logs".to_string(),
                    subtitle: None,
                    kind: CustomCommandKind::Shell,
                    target: "tail -f app.log".to_string(),
                    in_terminal: true,
                    cwd: Some("/tmp".to_string()),
                },
                CustomCommandConfig {
                    trigger: "bg".to_string(),
                    title: "Background Script".to_string(),
                    subtitle: None,
                    kind: CustomCommandKind::Shell,
                    target: "echo hi".to_string(),
                    in_terminal: false,
                    cwd: Some("~/Projects".to_string()),
                },
            ],
            ..DevSpotConfig::default()
        };

        let store = Arc::new(ConfigStore::in_memory(cfg));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = CustomCommandsPlugin::new(store, runner.clone());

        assert!(plugin.matches("gh"));
        assert!(plugin.matches("GH"));
        assert!(plugin.matches("  gH  "));
        assert!(plugin.matches("cmd"));
        assert!(plugin.matches("CMD notes"));
        assert!(plugin.matches("config"));
        assert!(!plugin.matches("unknown"));
        assert!(!plugin.matches(""));
        assert!(!plugin.matches("   "));

        let gh_items = plugin.query("GH").await.expect("gh query");
        assert_eq!(gh_items.len(), 1);
        assert_eq!(gh_items[0].score_hint, Some(100));
        assert_eq!(gh_items[0].badge.as_deref(), Some("URL"));

        // Multi-word query on direct 1-word trigger yields no direct trigger items
        let gh_extra = plugin.query("gh extra").await.expect("gh extra");
        assert!(gh_extra.is_empty());

        // `cmd` filters by trigger, subtitle, title, or target
        let cmd_by_sub = plugin.query("cmd Apple").await.expect("cmd subtitle");
        assert_eq!(cmd_by_sub.len(), 1);
        assert_eq!(cmd_by_sub[0].payload, "notes");

        let cmd_by_target = plugin.query("cmd github.com").await.expect("cmd target");
        assert_eq!(cmd_by_target.len(), 1);
        assert_eq!(cmd_by_target[0].payload, "gh");

        let all_cmds = plugin.query("cmd").await.expect("all cmds");
        assert_eq!(all_cmds.len(), 4);

        plugin.execute(&all_cmds[0]).await.expect("open url");
        plugin.execute(&all_cmds[1]).await.expect("open app");
        plugin
            .execute(&all_cmds[2])
            .await
            .expect("shell in terminal");
        plugin.execute(&all_cmds[3]).await.expect("shell detached");

        let expected_cwd = expand_tilde("~/Projects");
        let calls = runner.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls[0],
            (
                "open".to_string(),
                vec!["https://github.com".to_string()],
                None
            )
        );
        assert_eq!(
            calls[1],
            (
                "open".to_string(),
                vec!["-a".to_string(), "Notes".to_string()],
                None
            )
        );
        assert_eq!(calls[2].0, "osascript");
        assert_eq!(
            calls[3],
            (
                "sh".to_string(),
                vec!["-c".to_string(), "echo hi".to_string()],
                Some(expected_cwd)
            )
        );
    }

    #[tokio::test]
    async fn execute_rejects_unsafe_or_empty_targets_and_handles_empty_cmd_list() {
        let empty_plugin = CustomCommandsPlugin::new(
            Arc::new(ConfigStore::in_memory(DevSpotConfig::default())),
            Arc::new(RecordingRunner::default()),
        );
        let empty_res = empty_plugin.query("cmd").await.expect("empty cmd list");
        assert_eq!(empty_res.len(), 1);
        assert_eq!(empty_res[0].id, "custom_commands:hint:empty");
        let hint_exec = empty_plugin
            .execute(&empty_res[0])
            .await
            .expect("execute hint");
        assert!(matches!(
            hint_exec,
            ExecutionOutcome::RunCommand {
                hide_after: false,
                ..
            }
        ));

        let bad_commands = vec![
            CustomCommandConfig {
                trigger: "emptyurl".to_string(),
                title: "Empty URL".to_string(),
                subtitle: None,
                kind: CustomCommandKind::Url,
                target: "   ".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "spaceurl".to_string(),
                title: "Space URL".to_string(),
                subtitle: None,
                kind: CustomCommandKind::Url,
                target: "https://example.com with space".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "flagurl1".to_string(),
                title: "Flag URL -a".to_string(),
                subtitle: None,
                kind: CustomCommandKind::Url,
                target: "-a".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "flagurl2".to_string(),
                title: "Flag URL --open".to_string(),
                subtitle: None,
                kind: CustomCommandKind::Url,
                target: "--open".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "emptyapp".to_string(),
                title: "Empty App".to_string(),
                subtitle: None,
                kind: CustomCommandKind::App,
                target: "".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "flagapp".to_string(),
                title: "Flag App".to_string(),
                subtitle: None,
                kind: CustomCommandKind::App,
                target: "-Applications".to_string(),
                in_terminal: false,
                cwd: None,
            },
            CustomCommandConfig {
                trigger: "emptyshell".to_string(),
                title: "Empty Shell".to_string(),
                subtitle: None,
                kind: CustomCommandKind::Shell,
                target: "   ".to_string(),
                in_terminal: false,
                cwd: None,
            },
        ];

        let runner = Arc::new(RecordingRunner::default());
        let plugin = CustomCommandsPlugin::new(
            Arc::new(ConfigStore::in_memory(DevSpotConfig {
                commands: bad_commands,
                ..DevSpotConfig::default()
            })),
            runner.clone(),
        );

        let items = plugin.query("cmd").await.expect("list bad commands");
        assert_eq!(items.len(), 7);
        for item in &items {
            let err = plugin
                .execute(item)
                .await
                .expect_err("unsafe target must be rejected");
            assert!(
                matches!(err, PluginError::InvalidInput(_)),
                "expected InvalidInput for {}, got {err:?}",
                item.payload
            );
        }
        assert!(runner.calls().is_empty());
    }

    #[tokio::test]
    async fn config_commands_open_reload_error_on_malformed_and_copy_path() {
        let dir = unique_temp_dir("config");
        let cfg_path = dir.join("config.toml");
        let store = Arc::new(ConfigStore::new(cfg_path.clone(), DevSpotConfig::default()));
        let runner = Arc::new(RecordingRunner::default());
        let plugin = CustomCommandsPlugin::new(Arc::clone(&store), runner.clone());

        let items = plugin.query("config").await.expect("config query");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "custom_commands:config:open");
        assert_eq!(items[1].id, "custom_commands:config:reload");
        assert_eq!(items[2].id, "custom_commands:config:copy");

        let open_res = plugin.execute(&items[0]).await.expect("open config");
        assert!(matches!(
            open_res,
            ExecutionOutcome::RunCommand {
                hide_after: true,
                ..
            }
        ));
        assert!(cfg_path.exists());

        std::fs::write(
            &cfg_path,
            "max_scan_depth = 6\n[[commands]]\ntrigger = \"docs\"\ntitle = \"Docs\"\nkind = \"url\"\ntarget = \"https://docs.rs\"\n",
        )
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
        assert!(
            plugin
                .overview_hints()
                .iter()
                .any(|(payload, _, _)| payload == "docs")
        );

        // Malformed TOML surfaces error on Reload and preserves previous config & revision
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
