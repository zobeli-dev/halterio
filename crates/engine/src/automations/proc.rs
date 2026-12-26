//! Small child-process helpers for `git`, `gh` and preflight scripts: login
//! shell PATH, no console window on Windows, a timeout, killed on drop.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

/// Most output kept from a command.
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

fn command(program: &str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    halterio_harness::compose_login_shell_path(&mut cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

/// Run to completion; stdout on success, a short error otherwise.
pub(crate) async fn run(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = command(program);
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    finish(program, cmd, timeout).await
}

/// A shell command line (`sh -c`, `cmd /C` on Windows) with extra environment.
pub(crate) async fn shell(
    line: &str,
    cwd: &Path,
    env: &[(&str, &Path)],
    timeout: Duration,
) -> Result<String, String> {
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = command("cmd");
        cmd.args(["/C", line]);
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut cmd = command("sh");
        cmd.args(["-c", line]);
        cmd
    };
    cmd.current_dir(cwd);
    for (key, value) in env {
        cmd.env(key, value);
    }
    finish("preflight", cmd, timeout).await
}

async fn finish(
    label: &str,
    mut cmd: tokio::process::Command,
    timeout: Duration,
) -> Result<String, String> {
    let child = cmd
        .spawn()
        .map_err(|e| format!("{label} didn't start: {e}"))?;
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(output) => output.map_err(|e| format!("{label} failed: {e}"))?,
        Err(_) => return Err(format!("{label} timed out after {}s", timeout.as_secs())),
    };
    let mut stdout = output.stdout;
    stdout.truncate(OUTPUT_LIMIT);
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim().lines().last().unwrap_or_default().to_string();
    Err(if message.is_empty() {
        format!("{label} exited with {}", output.status)
    } else {
        format!("{label}: {message}")
    })
}
