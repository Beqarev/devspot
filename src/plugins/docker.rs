use std::sync::Arc;

use async_trait::async_trait;

use crate::core::command::CommandRunner;
use crate::core::config::ConfigStore;
use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};
use crate::core::terminal;

const DOCKER_PS_FORMAT: &str =
    "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}";

/// Parsed container row from `docker ps -a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

impl DockerContainer {
    pub fn is_running(&self) -> bool {
        self.state.eq_ignore_ascii_case("running")
    }
}

/// Validates that `id` is 12..=64 ASCII hexadecimal characters (`[0-9a-fA-F]`).
pub fn is_safe_docker_id(id: &str) -> bool {
    (12..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses tab-separated output from `docker ps -a --no-trunc --format ...`.
pub fn parse_docker_ps_output(raw: &[u8]) -> Vec<DockerContainer> {
    let text = String::from_utf8_lossy(raw);
    let mut containers = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            continue;
        }

        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 5 {
            continue;
        }

        let id = cols[0].trim();
        let name = cols[1].trim();
        let image = cols[2].trim();
        let state = cols[3].trim();
        let status = cols[4].trim();
        let ports = cols.get(5).map(|s| s.trim()).unwrap_or("");

        if !is_safe_docker_id(id) || name.is_empty() {
            continue;
        }

        containers.push(DockerContainer {
            id: id.to_string(),
            name: name.to_string(),
            image: image.to_string(),
            state: state.to_string(),
            status: status.to_string(),
            ports: ports.to_string(),
        });
    }

    containers.sort_by(|a, b| {
        (!a.is_running())
            .cmp(&!b.is_running())
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });

    containers
}

/// Plugin inspecting and controlling Docker containers (`docker` / `dk`).
pub struct DockerPlugin {
    config: Arc<ConfigStore>,
    runner: Arc<dyn CommandRunner>,
}

impl DockerPlugin {
    pub fn new(config: Arc<ConfigStore>, runner: Arc<dyn CommandRunner>) -> Self {
        Self { config, runner }
    }
}

fn extract_docker_filter(query: &str) -> Option<String> {
    let trimmed = query.trim();
    let first_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let prefix = &trimmed[..first_end];
    if !prefix.eq_ignore_ascii_case("docker") && !prefix.eq_ignore_ascii_case("dk") {
        return None;
    }
    Some(trimmed[first_end..].trim().to_ascii_lowercase())
}

fn map_docker_error(raw_reason: &str) -> String {
    let lower = raw_reason.to_ascii_lowercase();
    if lower.contains("cannot connect to the docker daemon")
        || lower.contains("is the docker daemon running")
    {
        "Docker daemon is not running. Start Docker Desktop or Colima and retry.".to_string()
    } else if lower.contains("no such file") || lower.contains("not found") {
        "Docker CLI (`docker`) was not found on PATH.".to_string()
    } else if raw_reason.trim().is_empty() {
        "docker command exited with non-zero status".to_string()
    } else {
        raw_reason.trim().to_string()
    }
}

fn short_id(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn container_is_running(item: &ActionItem) -> bool {
    item.id.starts_with("docker:container:running:")
        || item
            .badge
            .as_deref()
            .is_some_and(|b| b.eq_ignore_ascii_case("RUNNING"))
}

#[async_trait]
impl LauncherPlugin for DockerPlugin {
    fn id(&self) -> &'static str {
        "docker"
    }

    fn display_name(&self) -> &'static str {
        "Docker"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["docker", "dk"]
    }

    fn matches(&self, query: &str) -> bool {
        extract_docker_filter(query).is_some()
    }

    fn overview_hints(&self) -> Vec<(String, String, String)> {
        vec![
            (
                "docker".to_string(),
                "docker [filter]".to_string(),
                "List Docker containers, toggle start/stop, or open logs/shell".to_string(),
            ),
            (
                "dk".to_string(),
                "dk [filter]".to_string(),
                "Quick alias for Docker container controller".to_string(),
            ),
        ]
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let filter = extract_docker_filter(query).unwrap_or_default();

        let output = self
            .runner
            .run(
                "docker",
                &["ps", "-a", "--no-trunc", "--format", DOCKER_PS_FORMAT],
            )
            .await
            .map_err(|err| match err {
                PluginError::CommandFailed { command, reason } => PluginError::CommandFailed {
                    command,
                    reason: map_docker_error(&reason),
                },
                other => other,
            })?;

        if !output.status_success {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PluginError::CommandFailed {
                command: "docker ps -a".to_string(),
                reason: map_docker_error(&stderr),
            });
        }

        let containers = parse_docker_ps_output(&output.stdout);
        let items = containers
            .into_iter()
            .filter(|c| {
                if filter.is_empty() {
                    return true;
                }
                c.name.to_ascii_lowercase().contains(&filter)
                    || c.image.to_ascii_lowercase().contains(&filter)
                    || c.state.to_ascii_lowercase().contains(&filter)
                    || c.ports.to_ascii_lowercase().contains(&filter)
            })
            .map(|c| {
                let running = c.is_running();
                let subtitle = if c.ports.is_empty() {
                    format!("{} • {}", c.image, c.status)
                } else {
                    format!("{} • {} • {}", c.image, c.status, c.ports)
                };
                ActionItem {
                    id: format!(
                        "docker:container:{}:{}",
                        if running { "running" } else { "stopped" },
                        c.id
                    ),
                    plugin_id: self.id(),
                    title: c.name,
                    subtitle,
                    badge: Some(c.state.to_ascii_uppercase()),
                    payload: c.id,
                    score_hint: Some(if running { 100 } else { 70 }),
                    has_secondary_actions: true,
                }
            })
            .collect();

        Ok(items)
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        if item.id.starts_with("docker:container:") {
            let id = item.payload.trim();
            if !is_safe_docker_id(id) {
                return Err(PluginError::InvalidInput(format!(
                    "Unsafe or invalid Docker container ID `{id}`"
                )));
            }

            let running = container_is_running(item);
            let subcmd = if running { "stop" } else { "start" };
            let output = self.runner.run("docker", &[subcmd, id]).await?;
            if !output.status_success {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(PluginError::CommandFailed {
                    command: format!("docker {subcmd} {}", short_id(id)),
                    reason: map_docker_error(&stderr),
                });
            }

            return Ok(ExecutionOutcome::RunCommand {
                notice: Some(format!(
                    "{} {}",
                    if running { "Stopped" } else { "Started" },
                    item.title
                )),
                refresh_query: true,
                hide_after: false,
            });
        }

        if let Some(rest) = item.id.strip_prefix("docker:action:") {
            let (op, id) = rest.split_once(':').ok_or_else(|| {
                PluginError::InvalidInput(format!("Malformed docker action id `{}`", item.id))
            })?;
            let id = id.trim();
            if !is_safe_docker_id(id) {
                return Err(PluginError::InvalidInput(format!(
                    "Unsafe or invalid Docker container ID `{id}`"
                )));
            }

            match op {
                "start" | "stop" | "restart" | "rm" => {
                    let output = self.runner.run("docker", &[op, id]).await?;
                    if !output.status_success {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        return Err(PluginError::CommandFailed {
                            command: format!("docker {op} {}", short_id(id)),
                            reason: map_docker_error(&stderr),
                        });
                    }
                    let verb = match op {
                        "start" => "Started",
                        "stop" => "Stopped",
                        "restart" => "Restarted",
                        "rm" => "Removed",
                        _ => "Updated",
                    };
                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("{verb} container {}", short_id(id))),
                        refresh_query: true,
                        hide_after: false,
                    });
                }
                "logs" => {
                    let terminal = self.config.with_config(|cfg| cfg.terminal);
                    let cmd = format!("docker logs -f --tail 200 {}", terminal::shell_escape(id));
                    terminal::run_interactive_command(self.runner.as_ref(), terminal, &cmd, None)
                        .await?;
                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("Opened logs for {}", short_id(id))),
                        refresh_query: false,
                        hide_after: true,
                    });
                }
                "shell" => {
                    let terminal = self.config.with_config(|cfg| cfg.terminal);
                    let cmd = format!(
                        "docker exec -it {} /bin/sh -c 'command -v bash >/dev/null && exec bash || exec sh'",
                        terminal::shell_escape(id)
                    );
                    terminal::run_interactive_command(self.runner.as_ref(), terminal, &cmd, None)
                        .await?;
                    return Ok(ExecutionOutcome::RunCommand {
                        notice: Some(format!("Opened shell in {}", short_id(id))),
                        refresh_query: false,
                        hide_after: true,
                    });
                }
                "copy" => {
                    return Ok(ExecutionOutcome::CopyToClipboard {
                        text: id.to_string(),
                        notice: Some("Copied container ID".to_string()),
                        hide_after: true,
                    });
                }
                _ => {
                    return Err(PluginError::InvalidInput(format!(
                        "Unknown docker action `{op}`"
                    )));
                }
            }
        }

        Err(PluginError::InvalidInput(format!(
            "Unsupported docker item `{}`",
            item.id
        )))
    }

    async fn secondary_actions(
        &self,
        item: &ActionItem,
    ) -> Result<Option<(String, Vec<ActionItem>)>, PluginError> {
        if !item.id.starts_with("docker:container:") {
            return Ok(None);
        }

        let id = item.payload.trim();
        if !is_safe_docker_id(id) {
            return Err(PluginError::InvalidInput(format!(
                "Unsafe or invalid Docker container ID `{id}`"
            )));
        }

        let running = container_is_running(item);
        let short = short_id(id);
        let mut actions = Vec::new();

        if running {
            actions.push(ActionItem {
                id: format!("docker:action:stop:{id}"),
                plugin_id: self.id(),
                title: "Stop Container".to_string(),
                subtitle: format!("docker stop {short}"),
                badge: Some("STOP".to_string()),
                payload: id.to_string(),
                score_hint: Some(100),
                has_secondary_actions: false,
            });
        } else {
            actions.push(ActionItem {
                id: format!("docker:action:start:{id}"),
                plugin_id: self.id(),
                title: "Start Container".to_string(),
                subtitle: format!("docker start {short}"),
                badge: Some("START".to_string()),
                payload: id.to_string(),
                score_hint: Some(100),
                has_secondary_actions: false,
            });
        }

        actions.push(ActionItem {
            id: format!("docker:action:restart:{id}"),
            plugin_id: self.id(),
            title: "Restart Container".to_string(),
            subtitle: format!("docker restart {short}"),
            badge: Some("RESTART".to_string()),
            payload: id.to_string(),
            score_hint: Some(95),
            has_secondary_actions: false,
        });

        actions.push(ActionItem {
            id: format!("docker:action:logs:{id}"),
            plugin_id: self.id(),
            title: "View Logs in Terminal".to_string(),
            subtitle: format!("docker logs -f --tail 200 {short}"),
            badge: Some("LOGS".to_string()),
            payload: id.to_string(),
            score_hint: Some(90),
            has_secondary_actions: false,
        });

        if running {
            actions.push(ActionItem {
                id: format!("docker:action:shell:{id}"),
                plugin_id: self.id(),
                title: "Open Shell in Terminal".to_string(),
                subtitle: format!("docker exec -it {short} /bin/sh"),
                badge: Some("SHELL".to_string()),
                payload: id.to_string(),
                score_hint: Some(85),
                has_secondary_actions: false,
            });
        }

        actions.push(ActionItem {
            id: format!("docker:action:copy:{id}"),
            plugin_id: self.id(),
            title: "Copy Container ID".to_string(),
            subtitle: id.to_string(),
            badge: Some("COPY".to_string()),
            payload: id.to_string(),
            score_hint: Some(80),
            has_secondary_actions: false,
        });

        if !running {
            actions.push(ActionItem {
                id: format!("docker:action:rm:{id}"),
                plugin_id: self.id(),
                title: "Remove Container".to_string(),
                subtitle: format!("docker rm {short}"),
                badge: Some("REMOVE".to_string()),
                payload: id.to_string(),
                score_hint: Some(75),
                has_secondary_actions: false,
            });
        }

        Ok(Some((format!("Actions for {}", item.title), actions)))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;
    use crate::core::command::CommandOutput;
    use crate::core::config::DevSpotConfig;
    use crate::core::terminal::TerminalApp;

    struct MockDockerRunner {
        responses: Mutex<VecDeque<Result<CommandOutput, PluginError>>>,
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl MockDockerRunner {
        fn with_responses(responses: Vec<Result<CommandOutput, PluginError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().expect("lock").clone()
        }
    }

    #[async_trait]
    impl CommandRunner for MockDockerRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            self.calls.lock().expect("lock").push((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            self.responses
                .lock()
                .expect("lock")
                .pop_front()
                .unwrap_or_else(|| {
                    Ok(CommandOutput {
                        status_success: true,
                        stdout: Vec::new(),
                        stderr: Vec::new(),
                    })
                })
        }
    }

    #[test]
    fn safe_docker_id_validates_hex_lengths_and_rejects_flags_or_injection() {
        assert!(is_safe_docker_id("0123456789ab"));
        assert!(is_safe_docker_id("0123456789ABCDEF"));
        assert!(is_safe_docker_id(&"a".repeat(64)));

        assert!(!is_safe_docker_id(""));
        assert!(!is_safe_docker_id("short"));
        assert!(!is_safe_docker_id("0123456789a")); // 11 chars (< 12)
        assert!(!is_safe_docker_id(&"a".repeat(65))); // 65 chars (> 64)
        assert!(!is_safe_docker_id("012345678xyz")); // non-hex
        assert!(!is_safe_docker_id("-rf"));
        assert!(!is_safe_docker_id("--help"));
        assert!(!is_safe_docker_id("-0123456789a"));
        assert!(!is_safe_docker_id("012345 6789ab")); // spaces
        assert!(!is_safe_docker_id("0123456789ab;rm")); // semicolon
    }

    #[test]
    fn parse_docker_ps_output_handles_states_ports_malformed_utf8_and_deterministic_sort() {
        let mut raw = Vec::new();
        raw.extend_from_slice(
            b"bbbbbbbbbbbb\tzeta-exited\tredis:7\texited\tExited (0) 2 hours ago\t\n",
        );
        raw.extend_from_slice(
            b"cccccccccccc\tBeta-Paused\tnginx:alpine\tpaused\tUp 10m (Paused)\t80/tcp\n",
        );
        raw.extend_from_slice(
            b"dddddddddddd\tdelta-restarting\tapp:latest\trestarting\tRestarting (1) 3s ago\t\n",
        );
        raw.extend_from_slice(b"eeeeeeeeeeee\techo-created\tbusybox\tcreated\tCreated\t\n");
        raw.extend_from_slice(b"ffffffffffff\tomega-dead\talpine\tdead\tDead\t\n");
        raw.extend_from_slice(b"111111111111\tupsilon-unknown\tcustom:1\tcustomstate\tWeird\n"); // 5 cols (no ports col)
        raw.extend_from_slice(
            b"aaaaaaaaaaaa\tZeta-Running\tpostgres:16\trunning\tUp 5 minutes\t0.0.0.0:5432->5432/tcp\n",
        );
        raw.extend_from_slice(
            b"222222222222\talpha-running\tredis:7\tRUNNING\tUp 1 minute\t6379/tcp\n",
        );
        // Invalid UTF-8 bytes inside container name & status should be handled lossily
        raw.extend_from_slice(b"333333333333\tbad-\xff-utf8\timg:1\texited\tUp \xfe 1m\t\n");
        // Unsafe ID, empty name, and short rows must be skipped
        raw.extend_from_slice(b"-rf\tflag-id\tnginx\trunning\tUp 1m\t\n");
        raw.extend_from_slice(b"bad_id_12345\tbad-row\tnginx\trunning\tUp 1 minute\t\n");
        raw.extend_from_slice(b"444444444444\t\tnginx\trunning\tUp 1 minute\t\n");
        raw.extend_from_slice(b"malformed_row_without_tabs\n");
        raw.extend_from_slice(b"555555555555\ttoo-few\tnginx\trunning\n"); // only 4 cols

        let containers = parse_docker_ps_output(&raw);
        assert_eq!(containers.len(), 9);

        // Running containers first, sorted alphabetically case-insensitively
        assert_eq!(containers[0].name, "alpha-running");
        assert!(containers[0].is_running());
        assert_eq!(containers[1].name, "Zeta-Running");
        assert!(containers[1].is_running());

        // Non-running containers sorted alphabetically case-insensitively
        let non_running_names: Vec<&str> =
            containers[2..].iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            non_running_names,
            vec![
                "bad-\u{FFFD}-utf8",
                "Beta-Paused",
                "delta-restarting",
                "echo-created",
                "omega-dead",
                "upsilon-unknown",
                "zeta-exited",
            ]
        );
        assert!(containers.iter().all(|c| !c.is_running()
            || c.name.ends_with("Running")
            || c.name.ends_with("running")));

        let no_ports = containers
            .iter()
            .find(|c| c.name == "upsilon-unknown")
            .expect("5-col row");
        assert!(no_ports.ports.is_empty());
        assert_eq!(no_ports.state, "customstate");
    }

    #[tokio::test]
    async fn query_maps_daemon_offline_missing_cli_and_filters_by_name_image_state_port() {
        let sample = b"\
aaaaaaaaaaaa\tpg-local\tpostgres:16\trunning\tUp 10m\t0.0.0.0:5432->5432/tcp
bbbbbbbbbbbb\tredis-cache\tredis:7\texited\tExited (0) 1h ago\t
cccccccccccc\tweb-proxy\tnginx:alpine\tpaused\tUp 5m (Paused)\t8080/tcp
";
        let runner = Arc::new(MockDockerRunner::with_responses(vec![
            // 1. Daemon offline via stderr
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: b"Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?".to_vec(),
            }),
            // 2. Missing CLI via CommandFailed from runner
            Err(PluginError::CommandFailed {
                command: "docker ps -a".to_string(),
                reason: "No such file or directory (os error 2)".to_string(),
            }),
            // 3. Non-zero exit with empty stderr
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: vec![],
            }),
            // 4. Filter by port (`dk 5432`)
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            // 5. Filter by image (`docker postgres`)
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            // 6. Filter by name (`DK redis-cache`)
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            // 7. Filter by state (`DOCKER paused`)
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            // 8. Unfiltered (`docker`)
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
        ]));

        let plugin = DockerPlugin::new(
            Arc::new(ConfigStore::in_memory(DevSpotConfig::default())),
            runner,
        );

        assert!(plugin.matches("docker"));
        assert!(plugin.matches("DOCKER postgres"));
        assert!(plugin.matches("dk 5432"));
        assert!(!plugin.matches("dock"));
        assert!(!plugin.matches(""));

        let err_daemon = plugin.query("docker").await.expect_err("daemon offline");
        assert!(matches!(
            err_daemon,
            PluginError::CommandFailed { reason, .. } if reason.contains("Docker daemon is not running")
        ));

        let err_missing = plugin.query("docker").await.expect_err("missing cli");
        assert!(matches!(
            err_missing,
            PluginError::CommandFailed { reason, .. } if reason.contains("Docker CLI (`docker`) was not found")
        ));

        let err_empty = plugin.query("docker").await.expect_err("empty stderr");
        assert!(matches!(
            err_empty,
            PluginError::CommandFailed { reason, .. } if reason.contains("non-zero status")
        ));

        let by_port = plugin.query("dk 5432").await.expect("filter by port");
        assert_eq!(by_port.len(), 1);
        assert_eq!(by_port[0].title, "pg-local");
        assert!(by_port[0].has_secondary_actions);

        let by_image = plugin
            .query("docker postgres")
            .await
            .expect("filter by image");
        assert_eq!(by_image.len(), 1);
        assert_eq!(by_image[0].title, "pg-local");

        let by_name = plugin
            .query("DK redis-cache")
            .await
            .expect("filter by name");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].title, "redis-cache");
        // Empty ports should not produce trailing separator
        assert_eq!(by_name[0].subtitle, "redis:7 • Exited (0) 1h ago");

        let by_state = plugin
            .query("DOCKER paused")
            .await
            .expect("filter by state");
        assert_eq!(by_state.len(), 1);
        assert_eq!(by_state[0].title, "web-proxy");
        assert_eq!(by_state[0].badge.as_deref(), Some("PAUSED"));

        let all = plugin.query("docker").await.expect("all containers");
        assert_eq!(all.len(), 3);
    }

    #[tokio::test]
    async fn execute_toggles_runs_all_secondary_actions_and_rejects_unsafe_ids() {
        let cfg = DevSpotConfig {
            terminal: TerminalApp::Terminal,
            ..DevSpotConfig::default()
        };
        let runner = Arc::new(MockDockerRunner::with_responses(vec![]));
        let plugin = DockerPlugin::new(Arc::new(ConfigStore::in_memory(cfg)), runner.clone());

        let running_item = ActionItem {
            id: "docker:container:running:aaaaaaaaaaaa".to_string(),
            plugin_id: "docker",
            title: "api".to_string(),
            subtitle: "node:20".to_string(),
            badge: Some("RUNNING".to_string()),
            payload: "aaaaaaaaaaaa".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        };
        let stopped_item = ActionItem {
            id: "docker:container:stopped:bbbbbbbbbbbb".to_string(),
            plugin_id: "docker",
            title: "worker".to_string(),
            subtitle: "python:3.12".to_string(),
            badge: Some("EXITED".to_string()),
            payload: "bbbbbbbbbbbb".to_string(),
            score_hint: Some(70),
            has_secondary_actions: true,
        };

        let stop_res = plugin.execute(&running_item).await.expect("stop");
        assert_eq!(
            stop_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Stopped api".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        let start_res = plugin.execute(&stopped_item).await.expect("start");
        assert_eq!(
            start_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Started worker".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        // Verify full secondary action menus
        let running_menu = plugin
            .secondary_actions(&running_item)
            .await
            .expect("running menu")
            .expect("some");
        assert_eq!(running_menu.0, "Actions for api");
        let running_ids: Vec<&str> = running_menu.1.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            running_ids,
            vec![
                "docker:action:stop:aaaaaaaaaaaa",
                "docker:action:restart:aaaaaaaaaaaa",
                "docker:action:logs:aaaaaaaaaaaa",
                "docker:action:shell:aaaaaaaaaaaa",
                "docker:action:copy:aaaaaaaaaaaa",
            ]
        );

        let stopped_menu = plugin
            .secondary_actions(&stopped_item)
            .await
            .expect("stopped menu")
            .expect("some");
        assert_eq!(stopped_menu.0, "Actions for worker");
        let stopped_ids: Vec<&str> = stopped_menu.1.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            stopped_ids,
            vec![
                "docker:action:start:bbbbbbbbbbbb",
                "docker:action:restart:bbbbbbbbbbbb",
                "docker:action:logs:bbbbbbbbbbbb",
                "docker:action:copy:bbbbbbbbbbbb",
                "docker:action:rm:bbbbbbbbbbbb",
            ]
        );

        // Non-container item returns Ok(None)
        assert!(
            plugin
                .secondary_actions(&running_menu.1[0])
                .await
                .expect("non-container")
                .is_none()
        );

        // Execute Restart
        let restart_res = plugin.execute(&running_menu.1[1]).await.expect("restart");
        assert_eq!(
            restart_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Restarted container aaaaaaaaaaaa".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        // Execute Logs in terminal
        let logs_res = plugin
            .execute(&running_menu.1[2])
            .await
            .expect("logs in terminal");
        assert_eq!(
            logs_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Opened logs for aaaaaaaaaaaa".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        // Execute Shell in terminal
        let shell_res = plugin
            .execute(&running_menu.1[3])
            .await
            .expect("shell in terminal");
        assert_eq!(
            shell_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Opened shell in aaaaaaaaaaaa".to_string()),
                refresh_query: false,
                hide_after: true,
            }
        );

        // Execute Copy ID
        let copy_res = plugin.execute(&running_menu.1[4]).await.expect("copy id");
        assert_eq!(
            copy_res,
            ExecutionOutcome::CopyToClipboard {
                text: "aaaaaaaaaaaa".to_string(),
                notice: Some("Copied container ID".to_string()),
                hide_after: true,
            }
        );

        // Execute Remove on stopped container
        let rm_res = plugin.execute(&stopped_menu.1[4]).await.expect("remove");
        assert_eq!(
            rm_res,
            ExecutionOutcome::RunCommand {
                notice: Some("Removed container bbbbbbbbbbbb".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        // Unsafe ID rejections in execute (container & action) and secondary_actions
        let bad_container = ActionItem {
            payload: "bad;id".to_string(),
            ..running_item
        };
        assert!(matches!(
            plugin.execute(&bad_container).await,
            Err(PluginError::InvalidInput(_))
        ));
        assert!(matches!(
            plugin.secondary_actions(&bad_container).await,
            Err(PluginError::InvalidInput(_))
        ));

        let bad_action = ActionItem {
            id: "docker:action:rm:-rf".to_string(),
            payload: "-rf".to_string(),
            ..stopped_menu.1[4].clone()
        };
        assert!(matches!(
            plugin.execute(&bad_action).await,
            Err(PluginError::InvalidInput(_))
        ));

        // Malformed or unknown docker:action:* ids
        let malformed_action = ActionItem {
            id: "docker:action:malformed".to_string(),
            ..stopped_menu.1[4].clone()
        };
        assert!(matches!(
            plugin.execute(&malformed_action).await,
            Err(PluginError::InvalidInput(_))
        ));

        let unknown_op = ActionItem {
            id: "docker:action:nuke:aaaaaaaaaaaa".to_string(),
            ..stopped_menu.1[4].clone()
        };
        assert!(matches!(
            plugin.execute(&unknown_op).await,
            Err(PluginError::InvalidInput(_))
        ));

        let calls = runner.calls();
        assert_eq!(calls.len(), 6);
        assert_eq!(
            calls[0],
            (
                "docker".to_string(),
                vec!["stop".to_string(), "aaaaaaaaaaaa".to_string()]
            )
        );
        assert_eq!(
            calls[1],
            (
                "docker".to_string(),
                vec!["start".to_string(), "bbbbbbbbbbbb".to_string()]
            )
        );
        assert_eq!(
            calls[2],
            (
                "docker".to_string(),
                vec!["restart".to_string(), "aaaaaaaaaaaa".to_string()]
            )
        );
        assert_eq!(calls[3].0, "osascript");
        assert!(calls[3].1[5].contains("docker logs -f --tail 200 'aaaaaaaaaaaa'"));
        assert_eq!(calls[4].0, "osascript");
        assert!(calls[4].1[5].contains("docker exec -it 'aaaaaaaaaaaa' /bin/sh"));
        assert_eq!(
            calls[5],
            (
                "docker".to_string(),
                vec!["rm".to_string(), "bbbbbbbbbbbb".to_string()]
            )
        );
    }

    #[tokio::test]
    async fn execute_surfaces_docker_cli_failure_on_stop_and_rm() {
        let runner = Arc::new(MockDockerRunner::with_responses(vec![
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: b"Is the docker daemon running?".to_vec(),
            }),
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: b"cannot remove a running container".to_vec(),
            }),
        ]));
        let plugin = DockerPlugin::new(
            Arc::new(ConfigStore::in_memory(DevSpotConfig::default())),
            runner,
        );

        let container = ActionItem {
            id: "docker:container:running:aaaaaaaaaaaa".to_string(),
            plugin_id: "docker",
            title: "api".to_string(),
            subtitle: "node:20".to_string(),
            badge: Some("RUNNING".to_string()),
            payload: "aaaaaaaaaaaa".to_string(),
            score_hint: Some(100),
            has_secondary_actions: true,
        };
        let err_stop = plugin.execute(&container).await.expect_err("stop fails");
        assert!(matches!(
            err_stop,
            PluginError::CommandFailed { reason, .. } if reason.contains("Docker daemon is not running")
        ));

        let rm_action = ActionItem {
            id: "docker:action:rm:aaaaaaaaaaaa".to_string(),
            plugin_id: "docker",
            title: "Remove".to_string(),
            subtitle: String::new(),
            badge: None,
            payload: "aaaaaaaaaaaa".to_string(),
            score_hint: None,
            has_secondary_actions: false,
        };
        let err_rm = plugin.execute(&rm_action).await.expect_err("rm fails");
        assert!(matches!(
            err_rm,
            PluginError::CommandFailed { reason, .. } if reason.contains("cannot remove a running container")
        ));
    }
}
