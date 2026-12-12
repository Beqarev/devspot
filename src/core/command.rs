use std::path::Path;
use std::process::Stdio;

use async_trait::async_trait;

use crate::core::plugin::PluginError;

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

    async fn run_in_dir(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<CommandOutput, PluginError> {
        let _ = cwd;
        self.run(program, args).await
    }

    async fn spawn_detached(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<(), PluginError> {
        let output = self.run_in_dir(program, args, cwd).await?;
        if !output.status_success {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(PluginError::CommandFailed {
                command: format_command(program, args),
                reason: if stderr.is_empty() {
                    "command exited with non-zero status".to_string()
                } else {
                    stderr
                },
            });
        }
        Ok(())
    }
}

/// Production `CommandRunner` backed by `tokio::process::Command`.
#[derive(Debug, Default)]
pub struct TokioCommandRunner;

impl TokioCommandRunner {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl CommandRunner for TokioCommandRunner {
    async fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, PluginError> {
        self.run_in_dir(program, args, None).await
    }

    async fn run_in_dir(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<CommandOutput, PluginError> {
        let mut command = tokio::process::Command::new(program);
        command.args(args).kill_on_drop(true);
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }

        let output = command
            .output()
            .await
            .map_err(|err| PluginError::CommandFailed {
                command: format_command(program, args),
                reason: err.to_string(),
            })?;

        Ok(CommandOutput {
            status_success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }

    async fn spawn_detached(
        &self,
        program: &str,
        args: &[&str],
        cwd: Option<&Path>,
    ) -> Result<(), PluginError> {
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }

        let _child = command.spawn().map_err(|err| PluginError::CommandFailed {
            command: format_command(program, args),
            reason: err.to_string(),
        })?;

        Ok(())
    }
}

fn format_command(program: &str, args: &[&str]) -> String {
    if args.is_empty() {
        program.to_string()
    } else {
        format!("{program} {}", args.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RunOnlyRunner {
        success: bool,
        stderr: Vec<u8>,
    }

    #[async_trait]
    impl CommandRunner for RunOnlyRunner {
        async fn run(&self, _program: &str, _args: &[&str]) -> Result<CommandOutput, PluginError> {
            Ok(CommandOutput {
                status_success: self.success,
                stdout: Vec::new(),
                stderr: self.stderr.clone(),
            })
        }
    }

    #[tokio::test]
    async fn default_spawn_detached_delegates_to_run_and_maps_nonzero() {
        let ok_runner = RunOnlyRunner {
            success: true,
            stderr: Vec::new(),
        };
        assert!(
            ok_runner
                .spawn_detached("echo", &["hi"], Some(Path::new("/tmp")))
                .await
                .is_ok()
        );

        let err_runner = RunOnlyRunner {
            success: false,
            stderr: b"boom".to_vec(),
        };
        let err = err_runner
            .spawn_detached("false", &[], None)
            .await
            .expect_err("should fail");
        assert!(matches!(
            err,
            PluginError::CommandFailed { command, reason } if command == "false" && reason == "boom"
        ));
    }

    #[tokio::test]
    async fn tokio_runner_run_in_dir_and_spawn_detached_work() {
        let runner = TokioCommandRunner::new();
        let output = runner
            .run_in_dir("pwd", &[], Some(Path::new("/tmp")))
            .await
            .expect("pwd succeeds");
        assert!(output.status_success);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.trim().ends_with("tmp"));

        assert!(
            runner
                .spawn_detached("true", &[], Some(Path::new("/tmp")))
                .await
                .is_ok()
        );

        let missing = runner
            .spawn_detached("/nonexistent-binary-devspot-test", &[], None)
            .await
            .expect_err("missing binary fails");
        assert!(matches!(missing, PluginError::CommandFailed { .. }));
    }
}
