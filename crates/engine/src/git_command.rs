//! Git and `gh` as the person would run them: with the login shell's PATH,
//! so hooks, credential helpers and signing find the same tools they do in a
//! terminal, and with prompts off, so nothing waits on a terminal that isn't
//! there. [`crate::repos::Repos`] has the engine's own git, for quick reads.

use std::path::Path;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::EngineError;

pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(60);

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

pub(crate) struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// What to tell the person when the command failed: git's own last
    /// lines, which name the hook, the rejection or the missing login.
    pub fn failure(&self, what: &str) -> EngineError {
        let text = if self.stderr.trim().is_empty() {
            self.stdout.trim()
        } else {
            self.stderr.trim()
        };
        let tail: Vec<&str> = text.lines().rev().take(6).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        if tail.is_empty() {
            other(format!("{what} failed"))
        } else {
            other(tail.join("\n"))
        }
    }
}

pub(crate) async fn run(
    program: &str,
    root: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, EngineError> {
    let mut command = tokio::process::Command::new(program);
    halterio_harness::compose_login_shell_path(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.as_std_mut().creation_flags(0x08000000);
    }
    command
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(if stdin.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            other(format!("{program} is not installed or not on PATH"))
        } else {
            other(format!("could not run {program}: {error}"))
        }
    })?;
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), stdin) {
        // A child that exits without reading reports through its status.
        let _ = pipe.write_all(bytes).await;
    }
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| {
            other(format!(
                "{program} {} timed out",
                args.first().unwrap_or(&"")
            ))
        })?
        .map_err(|error| other(format!("{program} failed: {error}")))?;
    Ok(Output {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

pub(crate) async fn git(root: &Path, args: &[&str]) -> Result<Output, EngineError> {
    run("git", root, args, None, GIT_TIMEOUT).await
}
