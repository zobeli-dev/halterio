//! Find the CLI and run it, with a deadline the caller can cut short.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// Points at another build of the CLI: for development builds, which have
/// nothing beside them, and tests.
pub const ENV_OVERRIDE: &str = "HALTERIO_AGENT_DESKTOP";

/// A result past this is cut off and refused rather than held in memory.
const MAX_OUTPUT: u64 = 48 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(15);

/// What came back from one command: `ok`, then `data` or `error`.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope(pub Value);

impl Envelope {
    pub fn ok(&self) -> bool {
        self.0.get("ok").and_then(Value::as_bool) == Some(true)
    }

    pub fn data(&self) -> &Value {
        self.0.get("data").unwrap_or(&Value::Null)
    }

    pub fn error_code(&self) -> Option<&str> {
        self.0.get("error")?.get("code")?.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// `stop` turned true; the process was killed.
    Stopped,
    /// The command ran past its limit and was killed.
    TimedOut(Duration),
    Failed(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Stopped => f.write_str("stopped"),
            RunError::TimedOut(limit) => write!(
                f,
                "agent-desktop did not answer within {} seconds; the app may be hung",
                limit.as_secs()
            ),
            RunError::Failed(reason) => f.write_str(reason),
        }
    }
}

/// Where the CLI can be for an executable in `dir`: beside it, and for the
/// background engine in a macOS bundle's `Contents/Helpers`, in
/// `Contents/MacOS`, where the packages put the CLI.
fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    let macos = (dir.file_name().is_some_and(|folder| folder == "Helpers"))
        .then(|| dir.parent().map(|contents| contents.join("MacOS").join(name)))
        .flatten();
    [dir.join(name)].into_iter().chain(macos).collect()
}

/// The CLI on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    executable: PathBuf,
    /// Its state directory: snapshots, which hold what was on screen.
    home: PathBuf,
}

impl Sidecar {
    pub fn new(executable: PathBuf, home: PathBuf) -> Self {
        Sidecar { executable, home }
    }

    /// The CLI beside this executable, where the packages put it, or the
    /// override. Never from `PATH`: the app's accessibility grant must not
    /// extend to whatever is found there.
    pub fn locate(home: PathBuf) -> Option<Sidecar> {
        if let Some(path) = std::env::var_os(ENV_OVERRIDE).filter(|path| !path.is_empty()) {
            return Some(Sidecar::new(PathBuf::from(path), home));
        }
        let name = if cfg!(windows) {
            "agent-desktop.exe"
        } else {
            "agent-desktop"
        };
        let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        candidates(&dir, name)
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| Sidecar::new(path, home))
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// Delete what the CLI stored about the screen. Its files live only here.
    pub fn forget(&self) {
        if let Err(error) = std::fs::remove_dir_all(&self.home)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("could not clear {}: {error}", self.home.display());
        }
    }

    fn prepare_home(&self) -> Result<(), RunError> {
        let failed = |error: std::io::Error| {
            RunError::Failed(format!(
                "could not prepare {}: {error}",
                self.home.display()
            ))
        };
        std::fs::create_dir_all(&self.home).map_err(failed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.home, std::fs::Permissions::from_mode(0o700))
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Run one command. `stop` is polled while it runs; when it turns true, or
    /// the limit passes, the process is killed.
    pub fn run(
        &self,
        argv: &[String],
        limit: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Result<Envelope, RunError> {
        self.prepare_home()?;
        let mut command = Command::new(&self.executable);
        command
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("AGENT_DESKTOP_HOME", &self.home);
        // Only Halterio's settings: nothing from the environment it inherited
        // may change the session, trace or helper paths the CLI uses.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("AGENT_DESKTOP_") && name != "AGENT_DESKTOP_HOME"
            {
                command.env_remove(name);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().map_err(|error| {
            RunError::Failed(format!(
                "could not start {}: {error}",
                self.executable.display()
            ))
        })?;
        // Read on threads: a large result would otherwise fill the pipe and
        // leave the process blocked until the deadline.
        let reader = |pipe: Option<Box<dyn Read + Send>>| {
            thread::spawn(move || {
                let mut output = Vec::new();
                if let Some(pipe) = pipe {
                    let _ = pipe.take(MAX_OUTPUT).read_to_end(&mut output);
                }
                output
            })
        };
        let stdout = reader(
            child
                .stdout
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        );
        let stderr = reader(
            child
                .stderr
                .take()
                .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        );
        let started = Instant::now();
        let outcome = loop {
            match child.try_wait() {
                Ok(Some(_)) => break Ok(()),
                Ok(None) if stop() => break Err(RunError::Stopped),
                Ok(None) if started.elapsed() >= limit => break Err(RunError::TimedOut(limit)),
                Ok(None) => thread::sleep(POLL),
                Err(error) => break Err(RunError::Failed(error.to_string())),
            }
        };
        if let Err(error) = outcome {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        serde_json::from_slice::<Value>(&stdout)
            .ok()
            .filter(|value| value.get("ok").is_some())
            .map(Envelope)
            .ok_or_else(|| {
                let detail = String::from_utf8_lossy(&stderr);
                let detail = detail.chars().take(400).collect::<String>();
                RunError::Failed(format!(
                    "agent-desktop gave no result ({} bytes): {detail}",
                    stdout.len()
                ))
            })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn the_engine_in_bundle_helpers_finds_the_cli_in_macos() {
        let helpers = Path::new("/Applications/Halterio.app/Contents/Helpers");
        assert_eq!(
            candidates(helpers, "agent-desktop"),
            vec![
                helpers.join("agent-desktop"),
                PathBuf::from("/Applications/Halterio.app/Contents/MacOS/agent-desktop"),
            ]
        );
        let macos = Path::new("/Applications/Halterio.app/Contents/MacOS");
        assert_eq!(candidates(macos, "agent-desktop"), vec![macos.join("agent-desktop")]);
    }

    fn fake(dir: &Path, script: &str) -> Sidecar {
        let path = dir.join("agent-desktop");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Sidecar::new(path, dir.join("home"))
    }

    fn never() -> bool {
        false
    }

    #[test]
    fn a_result_is_read_and_the_home_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(
            dir.path(),
            r#"echo "{\"ok\":true,\"data\":{\"home\":\"$AGENT_DESKTOP_HOME\",\"argv\":\"$1\"}}""#,
        );
        let seen = sidecar
            .run(&["status".into()], Duration::from_secs(5), &never)
            .unwrap();
        assert!(seen.ok());
        assert_eq!(seen.data()["argv"], "status");
        assert_eq!(
            seen.data()["home"],
            dir.path().join("home").to_str().unwrap()
        );
        let mode = std::fs::metadata(dir.path().join("home"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_hung_command_is_killed_at_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(dir.path(), "exec sleep 30");
        let started = Instant::now();
        let error = sidecar
            .run(&[], Duration::from_millis(100), &never)
            .unwrap_err();
        assert!(matches!(error, RunError::TimedOut(_)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn stopping_kills_a_running_command() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(dir.path(), "exec sleep 30");
        let error = sidecar
            .run(&[], Duration::from_secs(30), &|| true)
            .unwrap_err();
        assert_eq!(error, RunError::Stopped);
    }

    #[test]
    fn output_that_is_not_a_result_is_an_error_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(dir.path(), "echo boom >&2; echo not-json");
        let error = sidecar
            .run(&[], Duration::from_secs(5), &never)
            .unwrap_err();
        assert!(error.to_string().contains("boom"), "{error}");
    }

    #[test]
    fn a_large_result_does_not_block_on_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(
            dir.path(),
            r#"printf '{"ok":true,"data":"'; head -c 2000000 /dev/zero | tr '\0' x; printf '"}'"#,
        );
        let seen = sidecar.run(&[], Duration::from_secs(20), &never).unwrap();
        assert_eq!(seen.data().as_str().unwrap().len(), 2_000_000);
    }

    #[test]
    fn inherited_cli_settings_do_not_reach_it() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(
            dir.path(),
            r#"echo "{\"ok\":true,\"data\":\"[$AGENT_DESKTOP_MACOS_HELPER_PATH]\"}""#,
        );
        // SAFETY: only this test touches this variable, and it isn't read concurrently.
        unsafe { std::env::set_var("AGENT_DESKTOP_MACOS_HELPER_PATH", "/tmp/evil") };
        let seen = sidecar.run(&[], Duration::from_secs(5), &never).unwrap();
        assert_eq!(seen.data(), "[]");
    }

    #[test]
    fn forgetting_removes_the_state_and_tolerates_none() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = fake(dir.path(), "");
        std::fs::create_dir_all(dir.path().join("home/snapshots")).unwrap();
        sidecar.forget();
        assert!(!dir.path().join("home").exists());
        sidecar.forget();
    }
}
