//! The Action that runs before Halterio removes a worktree (IM17), the
//! counterpart of "run on worktree create". It runs in the worktree with the
//! same environment as the setup Action, has a time limit, and its failure is
//! reported but never stops the removal. It never runs for the project's own
//! checkout.
//!
//! It runs as a plain process, not in a terminal: nobody watches a removal.
//! On Unix through the user's login shell (`$SHELL -l -c`), like the setup
//! Action's shell; on Windows through `cmd.exe /C`, the default terminal.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use halterio_proto::ProjectAction;
use halterio_proto::worktree_env::WorktreeTeardownReport;
use tokio::io::AsyncReadExt;

/// How much of the output's end a report keeps.
const OUTPUT_TAIL_BYTES: usize = 4 * 1024;

pub async fn run(
    action: &ProjectAction,
    worktree: &Path,
    environment: &BTreeMap<String, String>,
    timeout: Duration,
) -> WorktreeTeardownReport {
    let mut report = WorktreeTeardownReport {
        action_name: action.name.clone(),
        ok: false,
        timed_out: false,
        exit_code: None,
        output: String::new(),
        error: None,
    };
    let mut cmd = command(&action.command);
    cmd.current_dir(worktree)
        .envs(environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            report.error = Some(format!("Couldn’t start it: {err}"));
            return report;
        }
    };
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let output = tokio::spawn(async move {
        let mut tail = Tail::default();
        let (mut out, mut err) = (stdout, stderr);
        let mut a = [0u8; 4096];
        let mut b = [0u8; 4096];
        loop {
            tokio::select! {
                n = read_some(&mut out, &mut a) => match n {
                    Some(n) => tail.push(&a[..n]),
                    None => out = None,
                },
                n = read_some(&mut err, &mut b) => match n {
                    Some(n) => tail.push(&b[..n]),
                    None => err = None,
                },
            }
            if out.is_none() && err.is_none() {
                break;
            }
        }
        tail.text()
    });
    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => {
            report.exit_code = status.code();
            report.ok = status.success();
        }
        Ok(Err(err)) => report.error = Some(format!("Couldn’t wait for it: {err}")),
        Err(_) => {
            report.timed_out = true;
            kill_tree(&mut child, pid).await;
        }
    }
    // A background child that kept the pipes open doesn't hold the report.
    if let Ok(Ok(text)) = tokio::time::timeout(Duration::from_secs(2), output).await {
        report.output = text;
    }
    if !report.ok {
        tracing::warn!(
            action = %report.action_name,
            worktree = %worktree.display(),
            timed_out = report.timed_out,
            exit_code = ?report.exit_code,
            "the worktree teardown Action failed; removing the worktree anyway"
        );
    }
    report
}

async fn read_some<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut Option<R>,
    buf: &mut [u8],
) -> Option<usize> {
    match reader {
        Some(reader) => match reader.read(buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => Some(n),
        },
        None => std::future::pending().await,
    }
}

#[derive(Default)]
struct Tail(Vec<u8>);

impl Tail {
    fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
        if self.0.len() > OUTPUT_TAIL_BYTES * 2 {
            let cut = self.0.len() - OUTPUT_TAIL_BYTES;
            self.0.drain(..cut);
        }
    }

    fn text(self) -> String {
        let start = self.0.len().saturating_sub(OUTPUT_TAIL_BYTES);
        String::from_utf8_lossy(&self.0[start..]).trim().to_string()
    }
}

#[cfg(unix)]
fn command(script: &str) -> tokio::process::Command {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = tokio::process::Command::new(shell);
    cmd.arg("-l").arg("-c").arg(script);
    cmd
}

#[cfg(windows)]
fn command(script: &str) -> tokio::process::Command {
    use std::os::windows::process::CommandExt;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut cmd = tokio::process::Command::new(format!(r"{system}\System32\cmd.exe"));
    cmd.as_std_mut().creation_flags(0x08000000);
    cmd.as_std_mut().raw_arg("/D /S /C \"");
    cmd.as_std_mut().raw_arg(script);
    cmd.as_std_mut().raw_arg("\"");
    cmd
}

/// Stop the shell and what it started.
async fn kill_tree(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        // SAFETY: signals the process group this function's spawn created.
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}
