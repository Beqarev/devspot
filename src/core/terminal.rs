use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::command::CommandRunner;
use crate::core::plugin::PluginError;

/// Supported macOS terminal applications for opening directories and running interactive commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalApp {
    #[default]
    #[serde(alias = "Terminal", alias = "terminal.app", alias = "Terminal.app")]
    Terminal,
    #[serde(rename = "iterm", alias = "iTerm", alias = "iterm2", alias = "iTerm2")]
    ITerm,
    #[serde(alias = "Warp")]
    Warp,
    #[serde(alias = "Ghostty")]
    Ghostty,
}

impl TerminalApp {
    pub fn app_name(&self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::ITerm => "iTerm",
            Self::Warp => "Warp",
            Self::Ghostty => "Ghostty",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Terminal => "Terminal.app",
            Self::ITerm => "iTerm2",
            Self::Warp => "Warp",
            Self::Ghostty => "Ghostty",
        }
    }
}

/// POSIX single-quote shell escaping (`'` -> `'\''`, wrapped in `'...'`).
pub fn shell_escape(input: &str) -> String {
    let escaped = input.replace('\'', "'\\''");
    format!("'{escaped}'")
}

/// Escapes a string for safe embedding inside an AppleScript double-quoted string literal.
pub fn applescript_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => {}
            '\n' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Opens `dir` in the configured macOS terminal application.
pub async fn open_directory(
    runner: &dyn CommandRunner,
    terminal: TerminalApp,
    dir: &Path,
) -> Result<(), PluginError> {
    let dir_str = dir.to_string_lossy();
    if dir_str.trim().is_empty() {
        return Err(PluginError::InvalidInput(
            "Directory path cannot be empty".to_string(),
        ));
    }

    runner
        .spawn_detached("open", &["-a", terminal.app_name(), dir_str.as_ref()], None)
        .await
}

/// Runs an interactive shell command in the configured macOS terminal application.
pub async fn run_interactive_command(
    runner: &dyn CommandRunner,
    terminal: TerminalApp,
    command: &str,
    cwd: Option<&Path>,
) -> Result<(), PluginError> {
    let trimmed_cmd = command.trim();
    if trimmed_cmd.is_empty() {
        return Err(PluginError::InvalidInput(
            "Terminal command cannot be empty".to_string(),
        ));
    }

    let full_cmd = match cwd {
        Some(dir) if !dir.as_os_str().is_empty() => {
            let dir_str = dir.to_string_lossy();
            format!("cd {} && {trimmed_cmd}", shell_escape(dir_str.as_ref()))
        }
        _ => trimmed_cmd.to_string(),
    };

    match terminal {
        TerminalApp::Terminal | TerminalApp::Warp => {
            let do_script = format!("do script \"{}\"", applescript_escape(&full_cmd));
            runner
                .spawn_detached(
                    "osascript",
                    &[
                        "-e",
                        "tell application \"Terminal\"",
                        "-e",
                        "activate",
                        "-e",
                        &do_script,
                        "-e",
                        "end tell",
                    ],
                    None,
                )
                .await
        }
        TerminalApp::ITerm => {
            let write_text = format!(
                "tell current session of newWin to write text \"{}\"",
                applescript_escape(&full_cmd)
            );
            runner
                .spawn_detached(
                    "osascript",
                    &[
                        "-e",
                        "tell application \"iTerm\"",
                        "-e",
                        "activate",
                        "-e",
                        "set newWin to (create window with default profile)",
                        "-e",
                        &write_text,
                        "-e",
                        "end tell",
                    ],
                    None,
                )
                .await
        }
        TerminalApp::Ghostty => {
            let mut args = vec![
                "-na".to_string(),
                "Ghostty".to_string(),
                "--args".to_string(),
            ];
            if let Some(dir) = cwd
                && !dir.as_os_str().is_empty()
            {
                args.push(format!("--working-directory={}", dir.to_string_lossy()));
            }
            args.push(format!("--command=/bin/sh -c {}", shell_escape(&full_cmd)));
            let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
            runner.spawn_detached("open", &arg_refs, None).await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::core::command::CommandOutput;

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl RecordingRunner {
        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().expect("lock").clone()
        }
    }

    #[async_trait]
    impl CommandRunner for RecordingRunner {
        async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
            self.calls.lock().expect("lock").push((
                program.to_string(),
                args.iter().map(|s| s.to_string()).collect(),
            ));
            Ok(CommandOutput {
                status_success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        }
    }

    #[test]
    fn shell_and_applescript_escaping_sanitize_special_chars() {
        assert_eq!(shell_escape(""), "''");
        assert_eq!(shell_escape("hello world"), "'hello world'");
        assert_eq!(shell_escape("a'b'c"), "'a'\\''b'\\''c'");
        assert_eq!(shell_escape("\"quoted\""), "'\"quoted\"'");
        assert_eq!(shell_escape("back\\slash"), "'back\\slash'");
        assert_eq!(shell_escape("$HOME/${USER}"), "'$HOME/${USER}'");
        assert_eq!(
            shell_escape("foo; rm -rf / && $(whoami)"),
            "'foo; rm -rf / && $(whoami)'"
        );

        assert_eq!(applescript_escape(""), "");
        assert_eq!(
            applescript_escape("echo \"hi\"\\there\r\nnext\tcol"),
            "echo \\\"hi\\\"\\\\there next col"
        );
        assert_eq!(applescript_escape("a\nb\rc\td\x00\x07e"), "a bc de");
        assert_eq!(applescript_escape("\\\\\""), "\\\\\\\\\\\"");
    }

    #[test]
    fn terminal_app_deserializes_aliases_and_reports_names() {
        #[derive(Deserialize)]
        struct Wrapper {
            terminal: TerminalApp,
        }

        let cases = [
            ("terminal = \"Terminal.app\"", TerminalApp::Terminal),
            ("terminal = \"iTerm2\"", TerminalApp::ITerm),
            ("terminal = \"Warp\"", TerminalApp::Warp),
            ("terminal = \"ghostty\"", TerminalApp::Ghostty),
        ];

        for (raw, expected) in cases {
            let parsed: Wrapper = toml::from_str(raw).expect("parse terminal");
            assert_eq!(parsed.terminal, expected);
        }

        assert_eq!(TerminalApp::Terminal.app_name(), "Terminal");
        assert_eq!(TerminalApp::ITerm.app_name(), "iTerm");
        assert_eq!(TerminalApp::Warp.app_name(), "Warp");
        assert_eq!(TerminalApp::Ghostty.app_name(), "Ghostty");

        assert_eq!(TerminalApp::Terminal.display_name(), "Terminal.app");
        assert_eq!(TerminalApp::ITerm.display_name(), "iTerm2");
        assert_eq!(TerminalApp::Warp.display_name(), "Warp");
        assert_eq!(TerminalApp::Ghostty.display_name(), "Ghostty");
    }

    #[tokio::test]
    async fn open_directory_validates_and_launches_all_terminals() {
        let runner = RecordingRunner::default();
        for bad in ["", "   \t "] {
            let err = open_directory(&runner, TerminalApp::Terminal, Path::new(bad))
                .await
                .expect_err("empty/whitespace path fails");
            assert!(matches!(err, PluginError::InvalidInput(_)));
        }

        for app in [
            TerminalApp::Terminal,
            TerminalApp::ITerm,
            TerminalApp::Warp,
            TerminalApp::Ghostty,
        ] {
            open_directory(&runner, app, Path::new("/tmp/my repo"))
                .await
                .expect("open directory succeeds");
        }

        let calls = runner.calls();
        assert_eq!(
            calls,
            vec![
                (
                    "open".to_string(),
                    vec![
                        "-a".to_string(),
                        "Terminal".to_string(),
                        "/tmp/my repo".to_string()
                    ]
                ),
                (
                    "open".to_string(),
                    vec![
                        "-a".to_string(),
                        "iTerm".to_string(),
                        "/tmp/my repo".to_string()
                    ]
                ),
                (
                    "open".to_string(),
                    vec![
                        "-a".to_string(),
                        "Warp".to_string(),
                        "/tmp/my repo".to_string()
                    ]
                ),
                (
                    "open".to_string(),
                    vec![
                        "-a".to_string(),
                        "Ghostty".to_string(),
                        "/tmp/my repo".to_string()
                    ]
                ),
            ]
        );
    }

    #[tokio::test]
    async fn run_interactive_command_dispatches_per_terminal_and_rejects_empty() {
        let runner = RecordingRunner::default();

        for empty_cmd in ["", "   \t\n "] {
            let err = run_interactive_command(&runner, TerminalApp::Terminal, empty_cmd, None)
                .await
                .expect_err("empty command fails");
            assert!(matches!(err, PluginError::InvalidInput(_)));
        }

        run_interactive_command(
            &runner,
            TerminalApp::Terminal,
            "docker logs -f abc",
            Some(Path::new("/tmp/my'dir")),
        )
        .await
        .expect("terminal run");

        run_interactive_command(
            &runner,
            TerminalApp::ITerm,
            "echo \"ok\"",
            Some(Path::new("/tmp")),
        )
        .await
        .expect("iterm run");

        run_interactive_command(&runner, TerminalApp::Warp, "ls -la", None)
            .await
            .expect("warp fallback run");

        run_interactive_command(
            &runner,
            TerminalApp::Ghostty,
            "htop",
            Some(Path::new("/tmp")),
        )
        .await
        .expect("ghostty run with cwd");

        run_interactive_command(&runner, TerminalApp::Ghostty, "htop", None)
            .await
            .expect("ghostty run without cwd");

        let calls = runner.calls();
        assert_eq!(calls.len(), 5);

        // Terminal
        assert_eq!(calls[0].0, "osascript");
        assert_eq!(calls[0].1[1], "tell application \"Terminal\"");
        assert!(calls[0].1[5].contains(r#"cd '/tmp/my'\\''dir' && docker logs -f abc"#));

        // iTerm
        assert_eq!(calls[1].0, "osascript");
        assert_eq!(calls[1].1[1], "tell application \"iTerm\"");
        assert!(calls[1].1[7].contains("cd '/tmp' && echo \\\"ok\\\""));

        // Warp falls back to Terminal.app AppleScript
        assert_eq!(calls[2].0, "osascript");
        assert_eq!(calls[2].1[1], "tell application \"Terminal\"");
        assert_eq!(calls[2].1[5], "do script \"ls -la\"");

        // Ghostty with cwd
        assert_eq!(calls[3].0, "open");
        assert_eq!(calls[3].1[..3], ["-na", "Ghostty", "--args"]);
        assert!(calls[3].1.contains(&"--working-directory=/tmp".to_string()));
        assert!(
            calls[3]
                .1
                .iter()
                .any(|arg| arg == "--command=/bin/sh -c 'cd '\\''/tmp'\\'' && htop'")
        );

        // Ghostty without cwd
        assert_eq!(calls[4].0, "open");
        assert!(
            !calls[4]
                .1
                .iter()
                .any(|a| a.starts_with("--working-directory"))
        );
        assert!(
            calls[4]
                .1
                .contains(&"--command=/bin/sh -c 'htop'".to_string())
        );
    }
}
