use std::sync::Arc;

use async_trait::async_trait;

use crate::core::plugin::{ActionItem, ExecutionOutcome, LauncherPlugin, PluginError};

/// Parsed listening TCP socket entry from macOS `lsof`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortEntry {
    pub pid: u32,
    pub port: u16,
    pub process_name: String,
    pub user: String,
    pub address: String,
}

/// Captured subprocess output for testable command execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status_success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Mockable async subprocess execution seam.
#[async_trait]
pub trait CommandRunner: Send + Sync {
    async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError>;
}

/// Production `CommandRunner` backed by `tokio::process::Command`.
#[derive(Debug, Default)]
pub struct TokioCommandRunner;

#[async_trait]
impl CommandRunner for TokioCommandRunner {
    async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
        let output = tokio::process::Command::new(program)
            .args(args)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|err| PluginError::CommandFailed {
                command: format!("{program} {}", args.join(" ")),
                reason: err.to_string(),
            })?;

        Ok(CommandOutput {
            status_success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Plugin that lists listening TCP ports via `lsof` and kills selected PIDs.
pub struct PortKillerPlugin {
    runner: Arc<dyn CommandRunner>,
}

impl PortKillerPlugin {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    pub fn with_default_runner() -> Self {
        Self::new(Arc::new(TokioCommandRunner))
    }
}

/// Pure parser for `lsof -iTCP -sTCP:LISTEN -n -P` raw byte output.
pub fn parse_lsof_output(raw: &[u8]) -> Vec<PortEntry> {
    let text = String::from_utf8_lossy(raw);
    let mut entries = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_header_line(trimmed) {
            continue;
        }

        if let Some(entry) = parse_lsof_line(trimmed) {
            entries.push(entry);
        }
    }

    entries.sort_by(|a, b| {
        a.port
            .cmp(&b.port)
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.address.cmp(&b.address))
    });
    entries.dedup_by(|a, b| a.pid == b.pid && a.port == b.port);
    entries
}

fn is_header_line(trimmed: &str) -> bool {
    let mut cols = trimmed.split_whitespace();
    matches!((cols.next(), cols.next()), (Some("COMMAND"), Some("PID")))
}

fn parse_lsof_line(trimmed: &str) -> Option<PortEntry> {
    let cols: Vec<&str> = trimmed.split_whitespace().collect();
    if cols.len() < 9 {
        return None;
    }

    let process_name = cols[0].replace("\\x20", " ");
    let pid = cols[1].parse::<u32>().ok()?;
    if pid == 0 {
        return None;
    }
    let user = cols[2].to_string();

    // Standard `lsof` places `NAME` in column 8, optionally followed by `(LISTEN)`.
    let raw_name = cols[8];
    let address = raw_name.strip_suffix("(LISTEN)").unwrap_or(raw_name).trim();
    let (_, port_str) = address.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }

    Some(PortEntry {
        pid,
        port,
        process_name,
        user,
        address: address.to_string(),
    })
}

fn extract_filter(query: &str) -> Option<String> {
    let trimmed = query.trim();
    let first_end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let prefix = &trimmed[..first_end];
    if !prefix.eq_ignore_ascii_case("port") {
        return None;
    }
    Some(trimmed[first_end..].trim().to_ascii_lowercase())
}

#[async_trait]
impl LauncherPlugin for PortKillerPlugin {
    fn id(&self) -> &'static str {
        "port_killer"
    }

    fn display_name(&self) -> &'static str {
        "TCP Port Killer"
    }

    fn prefixes(&self) -> &'static [&'static str] {
        &["port"]
    }

    fn matches(&self, query: &str) -> bool {
        extract_filter(query).is_some()
    }

    async fn query(&self, query: &str) -> Result<Vec<ActionItem>, PluginError> {
        let filter = extract_filter(query).unwrap_or_default();
        let output = self
            .runner
            .run("lsof", &["-iTCP", "-sTCP:LISTEN", "-n", "-P"])
            .await?;

        if !output.status_success && !output.stderr.is_empty() {
            return Err(PluginError::CommandFailed {
                command: "lsof -iTCP -sTCP:LISTEN -n -P".to_string(),
                reason: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }

        if output.stdout.is_empty() && output.stderr.is_empty() {
            return Ok(Vec::new());
        }

        let entries = parse_lsof_output(&output.stdout);
        let items = entries
            .into_iter()
            .filter(|entry| {
                if filter.is_empty() {
                    return true;
                }
                entry.port.to_string().contains(&filter)
                    || entry.process_name.to_ascii_lowercase().contains(&filter)
            })
            .map(|entry| ActionItem {
                id: format!("port_killer:{}:{}", entry.pid, entry.port),
                plugin_id: self.id(),
                title: format!(":{} — {}", entry.port, entry.process_name),
                subtitle: format!(
                    "PID {} • {} • {} • Enter to kill -9",
                    entry.pid, entry.user, entry.address
                ),
                badge: Some(format!("PORT {}", entry.port)),
                payload: entry.pid.to_string(),
                score_hint: Some(100),
            })
            .collect();

        Ok(items)
    }

    async fn execute(&self, item: &ActionItem) -> Result<ExecutionOutcome, PluginError> {
        let pid = item
            .payload
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| PluginError::InvalidInput(format!("Invalid PID `{}`", item.payload)))?;

        let pid_str = pid.to_string();
        let output = self.runner.run("kill", &["-9", &pid_str]).await?;

        if !output.status_success {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr
                .to_ascii_lowercase()
                .contains("operation not permitted")
            {
                return Err(PluginError::PermissionDenied(format!(
                    "Cannot kill PID {pid}: {stderr}"
                )));
            }
            return Err(PluginError::CommandFailed {
                command: format!("kill -9 {pid}"),
                reason: if stderr.is_empty() {
                    "kill exited with non-zero status".to_string()
                } else {
                    stderr
                },
            });
        }

        Ok(ExecutionOutcome::RunCommand {
            notice: Some(format!("Killed PID {pid}")),
            refresh_query: true,
            hide_after: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use super::*;

    struct MockRunner {
        responses: Mutex<VecDeque<Result<CommandOutput, PluginError>>>,
        recorded: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl MockRunner {
        fn with_responses(responses: Vec<Result<CommandOutput, PluginError>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                recorded: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.recorded.lock().expect("lock recorded").clone()
        }
    }

    #[async_trait]
    impl CommandRunner for MockRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            self.recorded.lock().expect("lock recorded").push((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            self.responses
                .lock()
                .expect("lock responses")
                .pop_front()
                .expect("mock response available")
        }
    }

    #[test]
    fn parse_lsof_handles_ipv4_ipv6_escaped_spaces_malformed_and_dedup() {
        let raw = b"\
COMMAND     PID   USER   FD   TYPE             DEVICE SIZE/OFF NODE NAME
node      12345   beqa   21u  IPv4 0x1111111111111111      0t0  TCP *:3000 (LISTEN)
node      12345   beqa   22u  IPv6 0x2222222222222222      0t0  TCP [::]:3000 (LISTEN)
My\\x20App  999   beqa   10u  IPv6 0x3333333333333333      0t0  TCP [::1]:8000 (LISTEN)
postgres   5432   _pg    5u   IPv4 0x4444444444444444      0t0  TCP 127.0.0.1:5432 (LISTEN)
broken_row not_a_pid user 1u IPv4 0x1 0t0 TCP *:9000 (LISTEN)
short_row 123 user
zero_pid 0 user 1u IPv4 0x1 0t0 TCP *:7000 (LISTEN)
bad_port 444 user 1u IPv4 0x1 0t0 TCP *:notaport (LISTEN)
";

        let entries = parse_lsof_output(raw);
        assert_eq!(entries.len(), 3);

        assert_eq!(entries[0].port, 3000);
        assert_eq!(entries[0].pid, 12345);
        assert_eq!(entries[0].process_name, "node");

        assert_eq!(entries[1].port, 5432);
        assert_eq!(entries[1].pid, 5432);
        assert_eq!(entries[1].address, "127.0.0.1:5432");

        assert_eq!(entries[2].port, 8000);
        assert_eq!(entries[2].pid, 999);
        assert_eq!(entries[2].process_name, "My App");
    }

    #[test]
    fn parse_lsof_handles_non_utf8_bytes_without_panicking() {
        let raw = b"COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME\n\xff\xfeapp 42 user 3u IPv4 0x1 0t0 TCP 127.0.0.1:8080 (LISTEN)\n";
        let entries = parse_lsof_output(raw);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pid, 42);
        assert_eq!(entries[0].port, 8080);
    }

    #[tokio::test]
    async fn query_filters_by_port_or_process_name_and_handles_empty() {
        let sample = b"\
COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME
node 100 beqa 21u IPv4 0x1 0t0 TCP *:3000 (LISTEN)
postgres 200 beqa 22u IPv4 0x2 0t0 TCP 127.0.0.1:5432 (LISTEN)
";
        let runner = Arc::new(MockRunner::with_responses(vec![
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: vec![],
            }),
        ]));

        let plugin = PortKillerPlugin::new(runner.clone());

        let by_port = plugin.query("port 300").await.expect("filter by port");
        assert_eq!(by_port.len(), 1);
        assert_eq!(by_port[0].payload, "100");

        let by_name = plugin.query("port POST").await.expect("filter by name");
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].payload, "200");

        let empty = plugin.query("port").await.expect("empty stdout/stderr");
        assert!(empty.is_empty());

        let calls = runner.calls();
        assert_eq!(calls[0].0, "lsof");
    }

    #[tokio::test]
    async fn query_surfaces_lsof_stderr_failure() {
        let runner = Arc::new(MockRunner::with_responses(vec![Ok(CommandOutput {
            status_success: false,
            stdout: vec![],
            stderr: b"lsof: permission error".to_vec(),
        })]));
        let plugin = PortKillerPlugin::new(runner);

        let err = plugin.query("port").await.expect_err("should fail");
        assert!(matches!(err, PluginError::CommandFailed { .. }));
    }

    #[tokio::test]
    async fn execute_kills_pid_and_maps_permission_denied() {
        let runner = Arc::new(MockRunner::with_responses(vec![
            Ok(CommandOutput {
                status_success: true,
                stdout: vec![],
                stderr: vec![],
            }),
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: b"kill: 1: Operation not permitted".to_vec(),
            }),
        ]));
        let plugin = PortKillerPlugin::new(runner.clone());

        let item = ActionItem {
            id: "port_killer:1234:3000".to_string(),
            plugin_id: "port_killer",
            title: ":3000 — node".to_string(),
            subtitle: "PID 1234".to_string(),
            badge: None,
            payload: "1234".to_string(),
            score_hint: None,
        };

        let ok = plugin.execute(&item).await.expect("kill succeeds");
        assert_eq!(
            ok,
            ExecutionOutcome::RunCommand {
                notice: Some("Killed PID 1234".to_string()),
                refresh_query: true,
                hide_after: false,
            }
        );

        let perm_err = plugin
            .execute(&ActionItem {
                payload: "1".to_string(),
                ..item.clone()
            })
            .await
            .expect_err("permission denied");
        assert!(matches!(perm_err, PluginError::PermissionDenied(_)));

        let invalid_pid = plugin
            .execute(&ActionItem {
                payload: "0".to_string(),
                ..item
            })
            .await
            .expect_err("zero pid");
        assert!(matches!(invalid_pid, PluginError::InvalidInput(_)));
    }

    #[test]
    fn parse_lsof_handles_empty_whitespace_and_header_only_outputs() {
        assert!(parse_lsof_output(b"").is_empty());
        assert!(parse_lsof_output(b"   \n\t\r\n  ").is_empty());
        assert!(
            parse_lsof_output(
                b"COMMAND     PID   USER   FD   TYPE             DEVICE SIZE/OFF NODE NAME\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn parse_lsof_handles_escaped_names_ipv4_ipv6_variants_and_deterministic_sort() {
        let raw = b"\
COMMAND                   PID   USER   FD   TYPE             DEVICE SIZE/OFF NODE NAME
Code\\x20Helper\\x20(Plugin) 500   beqa   22u  IPv4 0x1111111111111111      0t0  TCP 0.0.0.0:9000 (LISTEN)
Google\\x20Chrome          100   beqa   21u  IPv4 0x2222222222222222      0t0  TCP 127.0.0.1:8080 (LISTEN)
postgres                  300   _pg     5u  IPv6 0x3333333333333333      0t0  TCP [::]:5432 (LISTEN)
node                      200   beqa   11u  IPv4 0x4444444444444444      0t0  TCP *:3000 (LISTEN)
node                      150   beqa   12u  IPv4 0x5555555555555555      0t0  TCP *:3000 (LISTEN)
node                      150   beqa   13u  IPv6 0x6666666666666666      0t0  TCP [::1]:3000 (LISTEN)
python3                   400   beqa   14u  IPv6 0x7777777777777777      0t0  TCP [::1]:8000 (LISTEN)
";

        let entries = parse_lsof_output(raw);
        assert_eq!(entries.len(), 6);

        assert_eq!((entries[0].port, entries[0].pid), (3000, 150));
        assert_eq!((entries[1].port, entries[1].pid), (3000, 200));
        assert_eq!((entries[2].port, entries[2].pid), (5432, 300));
        assert_eq!(entries[2].address, "[::]:5432");
        assert_eq!((entries[3].port, entries[3].pid), (8000, 400));
        assert_eq!(entries[3].address, "[::1]:8000");
        assert_eq!((entries[4].port, entries[4].pid), (8080, 100));
        assert_eq!(entries[4].process_name, "Google Chrome");
        assert_eq!((entries[5].port, entries[5].pid), (9000, 500));
        assert_eq!(entries[5].process_name, "Code Helper (Plugin)");
        assert_eq!(entries[5].address, "0.0.0.0:9000");
    }

    #[test]
    fn parse_lsof_skips_malformed_rows_and_handles_missing_listen_or_bad_utf8() {
        let raw = b"\
COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME
missing_port 101 beqa 10u IPv4 0x1 0t0 TCP 127.0.0.1 (LISTEN)
out_of_range 102 beqa 10u IPv4 0x1 0t0 TCP *:99999 (LISTEN)
zero_port 103 beqa 10u IPv4 0x1 0t0 TCP *:0 (LISTEN)
named_port 104 beqa 10u IPv4 0x1 0t0 TCP *:http (LISTEN)
alpha_pid abc beqa 10u IPv4 0x1 0t0 TCP *:4001 (LISTEN)
zero_pid 0 beqa 10u IPv4 0x1 0t0 TCP *:4002 (LISTEN)
truncated 105 beqa 10u IPv4
no_listen_col 106 beqa 10u IPv4 0x1 0t0 TCP 127.0.0.1:8081
bad\xffproc 123 beqa 10u IPv4 0x1 0t0 TCP *:4000 (LISTEN)
";

        let entries = parse_lsof_output(raw);
        assert_eq!(entries.len(), 2);

        assert_eq!(entries[0].pid, 123);
        assert_eq!(entries[0].port, 4000);
        assert!(entries[0].process_name.contains('\u{FFFD}'));

        assert_eq!(entries[1].pid, 106);
        assert_eq!(entries[1].port, 8081);
        assert_eq!(entries[1].address, "127.0.0.1:8081");
    }

    #[tokio::test]
    async fn query_handles_empty_success_chrome_filter_and_spawn_failure() {
        let sample = b"\
COMMAND PID USER FD TYPE DEVICE SIZE/OFF NODE NAME
node 100 beqa 21u IPv4 0x1 0t0 TCP *:3000 (LISTEN)
Google\\x20Chrome 200 beqa 22u IPv4 0x2 0t0 TCP 127.0.0.1:9222 (LISTEN)
";
        let runner = Arc::new(MockRunner::with_responses(vec![
            Ok(CommandOutput {
                status_success: true,
                stdout: vec![],
                stderr: vec![],
            }),
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            Ok(CommandOutput {
                status_success: true,
                stdout: sample.to_vec(),
                stderr: vec![],
            }),
            Err(PluginError::CommandFailed {
                command: "lsof -iTCP -sTCP:LISTEN -n -P".to_string(),
                reason: "No such file or directory".to_string(),
            }),
        ]));

        let plugin = PortKillerPlugin::new(runner);

        let empty_ok = plugin.query("port").await.expect("empty success");
        assert!(empty_ok.is_empty());

        let port_match = plugin.query("port 3000").await.expect("port 3000");
        assert_eq!(port_match.len(), 1);
        assert_eq!(port_match[0].payload, "100");

        let chrome_match = plugin.query("port chrome").await.expect("port chrome");
        assert_eq!(chrome_match.len(), 1);
        assert_eq!(chrome_match[0].payload, "200");
        assert!(chrome_match[0].title.contains("Google Chrome"));

        let spawn_err = plugin.query("port").await.expect_err("spawn failure");
        assert!(matches!(spawn_err, PluginError::CommandFailed { .. }));
    }

    #[tokio::test]
    async fn execute_rejects_invalid_pids_without_invoking_kill_and_maps_generic_kill_failures() {
        let runner = Arc::new(MockRunner::with_responses(vec![
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: b"kill: 999999: No such process".to_vec(),
            }),
            Ok(CommandOutput {
                status_success: false,
                stdout: vec![],
                stderr: vec![],
            }),
        ]));
        let plugin = PortKillerPlugin::new(runner.clone());

        let base_item = ActionItem {
            id: "port_killer:test".to_string(),
            plugin_id: "port_killer",
            title: ":3000 — node".to_string(),
            subtitle: "PID".to_string(),
            badge: None,
            payload: String::new(),
            score_hint: None,
        };

        for bad_pid in ["0", "", "   ", "abc", "-1"] {
            let err = plugin
                .execute(&ActionItem {
                    payload: bad_pid.to_string(),
                    ..base_item.clone()
                })
                .await
                .expect_err("invalid pid must error");
            assert!(
                matches!(err, PluginError::InvalidInput(_)),
                "unexpected error for `{bad_pid}`: {err:?}"
            );
        }
        assert!(
            runner.calls().is_empty(),
            "invalid PIDs must never invoke kill"
        );

        let no_such_proc = plugin
            .execute(&ActionItem {
                payload: "999999".to_string(),
                ..base_item.clone()
            })
            .await
            .expect_err("generic kill failure");
        match no_such_proc {
            PluginError::CommandFailed { command, reason } => {
                assert_eq!(command, "kill -9 999999");
                assert!(reason.contains("No such process"));
            }
            other => panic!("expected CommandFailed, got {other:?}"),
        }

        let empty_stderr = plugin
            .execute(&ActionItem {
                payload: "888888".to_string(),
                ..base_item
            })
            .await
            .expect_err("non-zero exit with empty stderr");
        assert!(matches!(empty_stderr, PluginError::CommandFailed { .. }));

        let calls = runner.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            (
                "kill".to_string(),
                vec!["-9".to_string(), "999999".to_string()]
            )
        );
        assert_eq!(
            calls[1],
            (
                "kill".to_string(),
                vec!["-9".to_string(), "888888".to_string()]
            )
        );
    }
}
