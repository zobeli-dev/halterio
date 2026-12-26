//! The in-process edge tests stand in for a Linux sandbox. Use the Bash and
//! coreutils shipped with Git for Windows, even when only git.exe is on PATH.

use std::io::{self, Write};
use std::os::windows::io::BorrowedHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::LazyLock;

use halterio_harness::windows_process::Job;
use tokio::process::{Child, Command};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

static BASH: LazyLock<PathBuf> = LazyLock::new(|| {
    let git = std::process::Command::new("git")
        .creation_flags(CREATE_NO_WINDOW)
        .arg("--exec-path")
        .env_remove("GIT_EXEC_PATH")
        .output()
        .expect("sandbox tests need Git for Windows");
    assert!(git.status.success(), "git --exec-path failed");
    // Git for Windows reports <installation>/<arch>/libexec/git-core.
    // Stay in that installation. A bash.exe on PATH can be a WSL launcher.
    let path = String::from_utf8(git.stdout).unwrap();
    Path::new(path.trim())
        .ancestors()
        .nth(3)
        .filter(|root| root.is_absolute())
        .map(|dir| dir.join("usr/bin/bash.exe"))
        .filter(|path| path.is_file())
        .expect("sandbox tests need Git for Windows with usr/bin/bash.exe")
});

fn bash() -> std::process::Command {
    let mut cmd = std::process::Command::new(&*BASH);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env("LC_ALL", "C.UTF-8")
        .args(["--noprofile", "--norc", "-c"]);
    cmd
}

pub(super) fn shell(command: &str, _login: bool) -> Command {
    let mut cmd = bash();
    cmd.arg(format!(
        "IFS= read -r _ || exit 1\nexport PATH=/usr/bin:/bin:$PATH\n{command}"
    ));
    cmd.into()
}

pub(super) fn pid_alive(pid: i32) -> bool {
    // $! is an MSYS PID. Query it in that same namespace, independently of the job.
    bash()
        .arg(format!("kill -0 {pid}"))
        .output()
        .unwrap()
        .status
        .success()
}

/// A separate, kill-on-close job for each simulated sandbox process group.
pub(super) struct Group(Job);

impl Group {
    pub(super) fn spawn(mut cmd: Command) -> io::Result<(Child, Self)> {
        // Bash blocks in its read builtin until the job owns it. Even a
        // script that immediately forks and exits cannot leave a child behind.
        let job = Job::new()?;
        let (reader, mut writer) = io::pipe()?;
        let child = cmd.stdin(reader).spawn()?;
        let handle = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("Bash exited"))?;
        // SAFETY: child owns this handle until after adopt returns.
        job.adopt(unsafe { BorrowedHandle::borrow_raw(handle) })?;
        writer.write_all(b"\n")?;
        Ok((child, Self(job)))
    }

    pub(super) fn alive(&self) -> bool {
        self.0.active_processes().expect("query sandbox job") != 0
    }

    pub(super) async fn signal(&self, _gentle: bool) {
        self.0.terminate().expect("terminate sandbox job");
    }

    pub(super) async fn kill(&self, child: &mut Child) -> Option<ExitStatus> {
        self.signal(false).await;
        tokio::time::timeout(super::KILL_GRACE, child.wait())
            .await
            .ok()?
            .ok()
    }
}
