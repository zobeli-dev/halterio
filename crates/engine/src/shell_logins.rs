//! Claude Code's sign-in from a Cloud computer's login shell
//! (docs/design/cloud-providers.md §3, "The person's own sign-ins").
//!
//! A provider that passes the person's agent sign-ins to a machine puts
//! Claude's in the variables of its shells, not in a file (Boat: `~/.bashrc`
//! reads them from a file it keeps current). The engine runs as a service,
//! which has no login shell, so it asks one: a clean `bash -l`, with none of
//! the engine's own environment, and only the names below are kept. Right
//! before a run, because the provider renews and changes them while the
//! machine runs. Nothing is written to disk or logged.
//!
//! Codex needs none of this: its sign-in is the machine's own
//! `~/.codex/auth.json`.

use std::path::Path;
use std::time::{Duration, Instant};

use halterio_proto::{AgentAccount, AgentAuthKind, HarnessId, PROVIDER_SIGN_IN_ACCOUNT};
use sha2::{Digest, Sha256};

/// Each of these signs Claude Code in by itself.
const SIGN_INS: [&str; 3] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
];
/// What goes with one: where it is good, and which plan it is.
const BESIDE: [&str; 2] = ["ANTHROPIC_BASE_URL", "CLAUDE_CODE_SUBSCRIPTION_TYPE"];

/// Starts the environment in the shell's output, after whatever its startup
/// files printed.
const MARK: &str = "__HALTERIO_LOGIN_ENV__";
/// Ends it.
const END: &str = "__HALTERIO_LOGIN_ENV_END__";
#[cfg_attr(not(unix), allow(dead_code))]
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
#[cfg_attr(not(unix), allow(dead_code))]
const SHELL_DEADLINE: Duration = Duration::from_secs(5);
/// One turn asks a few times: once for the credential, once to prepare.
const FRESH: Duration = Duration::from_secs(5);

/// Claude Code's sign-in as the login shell has it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ClaudeEnv(Vec<(&'static str, String)>);

impl ClaudeEnv {
    pub fn vars(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.0.iter().map(|(name, value)| (*name, value.as_str()))
    }

    /// Which sign-in it is, without saying it: another one reads as
    /// different.
    pub fn fingerprint(&self) -> String {
        let mut hash = Sha256::new();
        for (name, value) in &self.0 {
            hash.update(name.as_bytes());
            hash.update([0]);
            hash.update(value.as_bytes());
            hash.update([0]);
        }
        format!("shell:{}", hex(&hash.finalize()[..12]))
    }

    /// Its row among the computer's accounts. The provider's to change, so
    /// there is nothing to switch to or remove.
    pub fn account(&self, active: bool) -> AgentAccount {
        // With a key beside it, Claude Code runs on the key.
        let plan = self
            .0
            .iter()
            .all(|(name, _)| !matches!(*name, "ANTHROPIC_API_KEY" | "ANTHROPIC_AUTH_TOKEN"));
        AgentAccount {
            id: PROVIDER_SIGN_IN_ACCOUNT.into(),
            harness: HarnessId::ClaudeCode,
            email: None,
            display_name: Some(if plan { "Claude plan" } else { "API key" }.into()),
            plan_label: Some("From your cloud provider".into()),
            active,
            usage_windows: Vec::new(),
            usage_fetched_at: None,
            usage_error: None,
            organization: None,
            auth_kind: Some(if plan {
                AgentAuthKind::Oauth
            } else {
                AgentAuthKind::ApiKey
            }),
            switchable: false,
            saved_at: None,
            provider: None,
            sign_in_needed: false,
            device_login: true,
        }
    }
}

impl std::fmt::Debug for ClaudeEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.iter().map(|v| v.0)).finish()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads the login shell, once for calls close together.
#[derive(Default)]
pub struct ShellLogins {
    last: tokio::sync::Mutex<Option<(Instant, Option<ClaudeEnv>)>>,
}

impl ShellLogins {
    /// Claude Code's sign-in in a login shell of `home`'s owner, if it has
    /// one. A shell that doesn't answer in time leaves the last answer.
    pub async fn claude(&self, home: &Path) -> Option<ClaudeEnv> {
        self.ask(login_shell(home)).await
    }

    async fn ask(&self, shell: tokio::process::Command) -> Option<ClaudeEnv> {
        let mut last = self.last.lock().await;
        if let Some((at, found)) = last.as_ref()
            && at.elapsed() < FRESH
        {
            return found.clone();
        }
        let found = match read(shell).await {
            Ok(output) => claude_env(&output),
            Err(error) => {
                tracing::warn!(%error, "credentials: the login shell gave no environment");
                last.take().and_then(|(_, found)| found)
            }
        };
        *last = Some((Instant::now(), found.clone()));
        found
    }
}

/// A clean login shell of `home`'s owner that prints its environment between
/// the marks.
fn login_shell(home: &Path) -> tokio::process::Command {
    let mut shell = tokio::process::Command::new("/bin/bash");
    shell
        .arg("-l")
        .arg("-c")
        .arg(format!(
            "printf '\\0{MARK}\\0'; env -0; printf '\\0{END}\\0'"
        ))
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("TERM", "dumb")
        // Startup files can tell this from a person's shell.
        .env("HALTERIO_RESOLVING_ENVIRONMENT", "1")
        .current_dir(home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    for name in ["USER", "LOGNAME"] {
        if let Some(value) = std::env::var_os(name) {
            shell.env(name, value);
        }
    }
    shell
}

/// What `shell` prints, up to the end mark and not until the pipe closes: a
/// daemon started by a startup file holds it open.
#[cfg(unix)]
async fn read(mut shell: tokio::process::Command) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt as _;

    // SAFETY: setsid is async-signal-safe. The shell leads its own group, so
    // what its startup files leave running ends with it.
    unsafe {
        shell.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = shell.spawn().map_err(|e| e.to_string())?;
    let _group = Group(child.id());
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let mut output = Vec::new();
    let answered = tokio::time::timeout(SHELL_DEADLINE, async {
        let end = format!("\0{END}\0");
        let mut chunk = [0u8; 8192];
        loop {
            // The mark may come in two reads, and something left running may
            // write after it.
            let from = output.len().saturating_sub(end.len());
            match stdout.read(&mut chunk).await {
                Ok(0) => return Err("it ended early".to_string()),
                Ok(n) => output.extend_from_slice(&chunk[..n]),
                Err(error) => return Err(error.to_string()),
            }
            if output[from..]
                .windows(end.len())
                .any(|part| part == end.as_bytes())
            {
                return Ok(());
            }
            if output.len() > MAX_OUTPUT {
                return Err("it said too much".into());
            }
        }
    })
    .await;
    match answered {
        Ok(Ok(())) => Ok(output),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(format!("no answer in {} seconds", SHELL_DEADLINE.as_secs())),
    }
}

/// Only a Cloud computer asks, and those are Linux.
#[cfg(not(unix))]
async fn read(_shell: tokio::process::Command) -> Result<Vec<u8>, String> {
    Err("no login shell here".into())
}

/// Ends the shell's process group.
#[cfg(unix)]
struct Group(Option<u32>);

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            // SAFETY: the group is the shell's own fresh session, and the
            // shell isn't reaped before this, so the id is still its.
            unsafe { libc::kill(-(id as i32), libc::SIGKILL) };
        }
    }
}

/// The variables of a sign-in in `printf`'s mark and `env -0`'s output.
fn claude_env(output: &[u8]) -> Option<ClaudeEnv> {
    let mut entries = output.split(|b| *b == 0);
    entries.find(|entry| *entry == MARK.as_bytes())?;
    let mut found = Vec::new();
    for entry in entries.take_while(|entry| *entry != END.as_bytes()) {
        let Some((name, value)) = std::str::from_utf8(entry)
            .ok()
            .and_then(|entry| entry.split_once('='))
        else {
            continue;
        };
        let known = SIGN_INS.iter().chain(&BESIDE).find(|known| **known == name);
        if let Some(known) = known
            && !value.trim().is_empty()
        {
            found.push((*known, value.to_string()));
        }
    }
    found.sort();
    found
        .iter()
        .any(|(name, _)| SIGN_INS.contains(name))
        .then_some(ClaudeEnv(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(entries: &[&str]) -> Vec<u8> {
        format!("Welcome!\n\0{MARK}\0{}\0", entries.join("\0")).into_bytes()
    }

    #[test]
    fn only_a_sign_in_and_what_goes_with_it_is_kept() {
        let found = claude_env(&output(&[
            "HOME=/home/user",
            "GITHUB_TOKEN=ghp_x",
            "CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-a=b",
            "NOTE=two\nlines",
            "ANTHROPIC_API_KEY= ",
        ]))
        .unwrap();
        assert_eq!(
            found.vars().collect::<Vec<_>>(),
            [("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-a=b")]
        );
        // Neither shows what it is.
        assert!(!format!("{found:?}").contains("sk-ant"));
        assert!(!found.fingerprint().contains("sk-ant"));
        // An address alone signs nobody in, and no mark is no environment.
        assert_eq!(
            claude_env(&output(&["ANTHROPIC_BASE_URL=https://proxy.example"])),
            None
        );
        assert_eq!(
            claude_env(b"CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-a\0"),
            None
        );
    }

    #[test]
    fn a_renewed_sign_in_reads_as_another() {
        let of = |token: &str| claude_env(&output(&[&format!("ANTHROPIC_AUTH_TOKEN={token}")]));
        assert_eq!(
            of("a").unwrap().fingerprint(),
            of("a").unwrap().fingerprint()
        );
        assert_ne!(
            of("a").unwrap().fingerprint(),
            of("b").unwrap().fingerprint()
        );
    }

    /// [`login_shell`] with only `home`'s profile: the system's may set `HOME`
    /// (Blacksmith's CI machines).
    #[cfg(unix)]
    fn own_profile_shell(home: &Path) -> tokio::process::Command {
        let shell = login_shell(home);
        let args: Vec<_> = shell.as_std().get_args().collect();
        assert_eq!(args[..2], ["-l", "-c"]);
        let mut own = tokio::process::Command::new(shell.as_std().get_program());
        own.args(&args[1..])
            .env_clear()
            .envs(
                shell
                    .as_std()
                    .get_envs()
                    .filter_map(|(name, value)| Some((name, value?))),
            )
            .env("BASH_ENV", home.join(".bash_profile"))
            .current_dir(home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        own
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_login_shell_is_asked_and_startup_output_ignored() {
        let home = tempfile::tempdir().unwrap();
        let profile = home.path().join(".bash_profile");
        std::fs::write(
            &profile,
            "echo hello; sleep 60 & export CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-shell ANTHROPIC_BASE_URL=https://proxy.example OTHER=1\n",
        )
        .unwrap();
        let logins = ShellLogins::default();
        // Something left running holds the pipe: the answer doesn't wait.
        let asked = Instant::now();
        let found = logins.ask(own_profile_shell(home.path())).await.unwrap();
        assert!(asked.elapsed() < SHELL_DEADLINE);
        assert_eq!(
            found.account(true).display_name.as_deref(),
            Some("Claude plan")
        );
        assert_eq!(
            found.vars().collect::<Vec<_>>(),
            [
                ("ANTHROPIC_BASE_URL", "https://proxy.example"),
                ("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-shell"),
            ]
        );
        // Asked again right away: the same answer, without another shell.
        std::fs::write(&profile, "").unwrap();
        assert_eq!(
            logins.ask(own_profile_shell(home.path())).await,
            Some(found)
        );
        assert_eq!(
            ShellLogins::default()
                .ask(own_profile_shell(home.path()))
                .await,
            None
        );
    }
}
