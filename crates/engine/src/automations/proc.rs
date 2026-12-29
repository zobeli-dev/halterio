//! Small child-process helpers for `git`, `gh`, preflight scripts and a
//! bug's measurement (`crate::hive_outcome`): login shell PATH, no console
//! window on Windows, a timeout, killed on drop.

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

/// A shell command line (`sh -c`, `cmd /C` on Windows) with extra
/// environment. `label` names it in an error: "preflight timed out after 5s".
/// What it leaves running in the background goes on.
pub(crate) async fn shell(
    label: &str,
    line: &str,
    cwd: &Path,
    env: &[(&str, &Path)],
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = shell_command(line, cwd);
    for (key, value) in env {
        cmd.env(key, value);
    }
    finish(label, cmd, timeout).await
}

/// [`shell`], and it ends with everything it started, also when the future is
/// dropped: for a line the host runs again and again by itself.
pub(crate) async fn shell_whole(
    label: &str,
    line: &str,
    cwd: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = shell_command(line, cwd);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd
        .spawn()
        .map_err(|e| format!("{label} didn't start: {e}"))?;
    let _tree = Tree::of(&child);
    wait(label, child, timeout).await
}

fn shell_command(line: &str, cwd: &Path) -> tokio::process::Command {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = command("cmd");
        // As typed: `cmd` doesn't read the backslash quoting `args` writes.
        cmd.as_std_mut().raw_arg("/D /S /C \"");
        cmd.as_std_mut().raw_arg(line);
        cmd.as_std_mut().raw_arg("\"");
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut cmd = command("sh");
        cmd.args(["-c", line]);
        cmd
    };
    cmd.current_dir(cwd);
    cmd
}

/// What a shell line started, ended when this goes: `kill_on_drop` reaches
/// the shell alone, and a script's own children would go on without it.
struct Tree {
    #[cfg(unix)]
    group: Option<libc::pid_t>,
    /// Closing it ends every process in it. `None` when Windows refused one;
    /// the shell itself is still killed.
    #[cfg(windows)]
    _job: Option<halterio_harness::windows_process::Job>,
}

impl Tree {
    fn of(child: &tokio::process::Child) -> Self {
        Self {
            #[cfg(unix)]
            group: child.id().map(|pid| pid as libc::pid_t),
            #[cfg(windows)]
            _job: child.raw_handle().and_then(|handle| {
                let job = halterio_harness::windows_process::Job::new().ok()?;
                // SAFETY: the child is alive in the caller, so its handle is
                // open for this call.
                let process = unsafe { std::os::windows::io::BorrowedHandle::borrow_raw(handle) };
                job.adopt(process).ok()?;
                Some(job)
            }),
        }
    }
}

#[cfg(unix)]
impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            // SAFETY: signals only the process group `shell_whole` made.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
}

async fn finish(
    label: &str,
    mut cmd: tokio::process::Command,
    timeout: Duration,
) -> Result<String, String> {
    let child = cmd
        .spawn()
        .map_err(|e| format!("{label} didn't start: {e}"))?;
    wait(label, child, timeout).await
}

async fn wait(
    label: &str,
    child: tokio::process::Child,
    timeout: Duration,
) -> Result<String, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_shell_line_runs_as_typed_and_says_whose_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let run = |line: &'static str| {
            shell_whole("measurement", line, dir.path(), Duration::from_secs(30))
        };
        assert_eq!(run("echo 8").await.unwrap().trim(), "8");
        let quoted = run("echo \"a b\"&& echo 9").await.unwrap();
        assert_eq!(quoted.lines().last().map(str::trim), Some("9"), "{quoted}");
        let error = run("exit 3").await.unwrap_err();
        assert!(error.starts_with("measurement exited with "), "{error}");
    }

    /// The timeout ends what the line started too, not only its shell.
    #[tokio::test]
    async fn a_line_that_takes_too_long_ends_with_its_children() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let line = "cmd /C \"ping -n 5 127.0.0.1 >nul & echo x>late\"";
        #[cfg(not(windows))]
        let line = "sh -c 'sleep 4; echo x > late'; true";
        let error = shell_whole("measurement", line, dir.path(), Duration::from_secs(1))
            .await
            .unwrap_err();
        assert_eq!(error, "measurement timed out after 1s");
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!dir.path().join("late").exists());
    }
}
