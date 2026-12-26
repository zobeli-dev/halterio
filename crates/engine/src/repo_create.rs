//! New project from scratch (T17): a fresh folder with `git init -b main`
//! in the folder the person browsed to (or `{data_dir}/repos`), and, when
//! asked, a GitHub repository made with the `gh` CLI on this computer and
//! set as the folder's `origin`.
//!
//! - **Name.** One folder name: letters, digits, `.`, `_` and `-`; anything
//!   else becomes `-`, a leading `-` is dropped (it would read as an option
//!   to `gh`), and `.`/`..`-only names are refused, so the name can never
//!   leave the parent folder. The same name is the GitHub repository's.
//! - **Parent.** An absolute path to an existing folder, resolved once
//!   (symlinks included); the new folder must not exist yet.
//! - **No commit, no template.** The folder is empty but for `.git`.
//! - **GitHub.** `gh repo create --private|--public --source . --remote
//!   origin -- <name>` in the new folder, as the account `gh` is signed in
//!   to (no organization picker). Private unless public is asked for. A
//!   GitHub failure keeps the local project and is reported beside it.
//! - **Where it may be asked from.** This computer, or a paired one over
//!   Direct Link (`workspace` scope). The account relay refuses the GitHub
//!   half and the status check ([`refuse_over_relay`]): `gh` acts as this
//!   computer's GitHub account.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use halterio_proto::new_project::{
    CreatedRepo, GITHUB_OVER_RELAY_REFUSAL, GithubCliStatus, NewProjectGithub,
    NewProjectGithubOutcome,
};
use halterio_rpc::{RpcError, RpcReply, RpcService, methods};

use crate::EngineError;
use crate::repos::Repos;

const GH_CREATE_TIMEOUT: Duration = Duration::from_secs(60);
const GH_STATUS_TIMEOUT: Duration = Duration::from_secs(15);

pub use halterio_proto::new_project::folder_name;

/// The error for a name [`folder_name`] refuses.
pub fn invalid_name() -> EngineError {
    EngineError::Other(
        "That name can’t be a folder name. Use letters, numbers, dots, dashes or underscores."
            .into(),
    )
}

/// The parent folder a new project goes in: absolute, existing, resolved.
pub fn parent_folder(parent: &str) -> Result<PathBuf, EngineError> {
    let path = Path::new(parent.trim());
    if !path.is_absolute() {
        return Err(EngineError::Other(format!(
            "Pick a folder to put the project in (not {parent:?})."
        )));
    }
    match std::fs::canonicalize(path) {
        // No `\\?\` verbatim prefix on Windows, so the project's path matches
        // the folder browser's and Git accepts it (as folder_browser_path does).
        #[cfg(windows)]
        Ok(resolved) if resolved.is_dir() => Ok(dunce::simplified(&resolved).to_path_buf()),
        #[cfg(not(windows))]
        Ok(resolved) if resolved.is_dir() => Ok(resolved),
        _ => Err(EngineError::Other(format!(
            "No such folder: {}",
            path.display()
        ))),
    }
}

/// `CreateRepo`: the local repository, then GitHub when asked. Fails only
/// when the local half does.
pub(crate) async fn create(
    repos: &Repos,
    gh: &dyn GhRunner,
    name: &str,
    parent: Option<&str>,
    github: Option<NewProjectGithub>,
) -> Result<CreatedRepo, EngineError> {
    let repo = repos.create_in(name, parent).await?;
    let github = match github {
        Some(options) => {
            let folder = PathBuf::from(&repo.path);
            let mut outcome = create_on_github(gh, &folder, &repo.name, options.private).await;
            if outcome.url.is_none()
                && outcome.error.is_none()
                && let Ok(url) = repos.git(&["remote", "get-url", "origin"], Some(&folder)).await
            {
                outcome.url = Some(url.trim().to_owned()).filter(|url| !url.is_empty());
            }
            if let Some(error) = &outcome.error {
                tracing::warn!(path = %repo.path, %error, "new project: GitHub repository not created");
            }
            Some(outcome)
        }
        None => None,
    };
    Ok(CreatedRepo { repo, github })
}

/// `gh repo create` for the fresh repository at `folder`.
pub(crate) async fn create_on_github(
    gh: &dyn GhRunner,
    folder: &Path,
    name: &str,
    private: bool,
) -> NewProjectGithubOutcome {
    let failed = |error: String| NewProjectGithubOutcome {
        url: None,
        error: Some(error),
    };
    let args = [
        "repo",
        "create",
        if private { "--private" } else { "--public" },
        "--source",
        ".",
        "--remote",
        "origin",
        // The name is never read as an option.
        "--",
        name,
    ];
    match gh.run(&args, Some(folder), GH_CREATE_TIMEOUT).await {
        GhRun::Missing => failed(missing_message().into()),
        GhRun::TimedOut => failed("GitHub took too long to answer. The project was made without it.".into()),
        GhRun::Failed(error) => failed(format!("gh didn’t run: {error}")),
        GhRun::Exited {
            success: true,
            stdout,
            ..
        } => NewProjectGithubOutcome {
            url: stdout
                .lines()
                .map(str::trim)
                .find(|line| line.starts_with("https://"))
                .map(str::to_owned),
            error: None,
        },
        GhRun::Exited { stderr, stdout, .. } => failed(create_failure(name, &stderr, &stdout)),
    }
}

fn missing_message() -> &'static str {
    // Shown on whichever computer asked, so it names neither.
    "The GitHub CLI (gh) isn’t installed on the computer the project is on."
}

/// `gh repo create`'s failure, in words for people where it is a known one.
fn create_failure(name: &str, stderr: &str, stdout: &str) -> String {
    let lower = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    if is_signed_out(&lower) {
        return "The GitHub CLI isn’t signed in on the computer the project is on (gh auth login).".into();
    }
    if lower.contains("name already exists") || lower.contains("already exists on this account")
    {
        return format!("You already have a GitHub repository named {name}.");
    }
    let line = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no output");
    let line: String = line.chars().take(200).collect();
    format!("gh repo create failed: {line}")
}

fn is_signed_out(lower: &str) -> bool {
    lower.contains("not logged in")
        || lower.contains("gh auth login")
        || lower.contains("authentication required")
        || lower.contains("bad credentials")
}

/// `GithubCliStatus`: installed and signed in to github.com? Read on
/// demand only (the New project form asks when it opens).
pub(crate) async fn status(gh: &dyn GhRunner) -> GithubCliStatus {
    match gh
        .run(
            &["auth", "status", "--hostname", "github.com"],
            None,
            GH_STATUS_TIMEOUT,
        )
        .await
    {
        GhRun::Missing => GithubCliStatus::Missing,
        GhRun::Exited { success: true, .. } => GithubCliStatus::Ready {
            login: login(gh).await,
        },
        // Signed out, an expired token, or GitHub unreachable: the box
        // stays off either way, with the same advice.
        GhRun::Exited { .. } | GhRun::TimedOut | GhRun::Failed(_) => GithubCliStatus::SignedOut,
    }
}

/// The signed-in account, from `gh`'s local config (no network). Unknown
/// when a token in the environment may belong to someone else.
async fn login(gh: &dyn GhRunner) -> Option<String> {
    if ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return None;
    }
    match gh
        .run(
            &["config", "get", "user", "-h", "github.com"],
            None,
            Duration::from_secs(5),
        )
        .await
    {
        GhRun::Exited {
            success: true,
            stdout,
            ..
        } => Some(stdout.trim().to_owned()).filter(|login| {
            !login.is_empty()
                && login.len() <= 39
                && login
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }),
        _ => None,
    }
}

/// How one `gh` call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GhRun {
    /// No `gh` on PATH.
    Missing,
    TimedOut,
    /// It couldn't be started or read for another reason.
    Failed(String),
    Exited {
        success: bool,
        stdout: String,
        stderr: String,
    },
}

/// Runs `gh`; tests answer from a script instead.
#[async_trait]
pub(crate) trait GhRunner: Send + Sync {
    async fn run(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> GhRun;
}

/// The real `gh`: the login shell's PATH, no prompts, github.com, no
/// console window on Windows, killed when it takes too long.
pub(crate) struct SystemGh;

#[async_trait]
impl GhRunner for SystemGh {
    async fn run(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> GhRun {
        let mut command = tokio::process::Command::new("gh");
        halterio_harness::compose_login_shell_path(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.as_std_mut().creation_flags(0x08000000);
        }
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_HOST", "github.com")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return GhRun::Missing,
            Err(error) => return GhRun::Failed(error.to_string()),
        };
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Err(_) => GhRun::TimedOut,
            Ok(Err(error)) => GhRun::Failed(error.to_string()),
            Ok(Ok(output)) => GhRun::Exited {
                success: output.status.success(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            },
        }
    }
}

/// Wrap the service the account relay serves: no GitHub repository is made,
/// and no `gh` state is read, for a client the edge carries. A plain
/// `CreateRepo` (no `github`) passes.
pub fn refuse_over_relay(inner: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
    struct NoGithub(Arc<dyn RpcService>);

    #[async_trait]
    impl RpcService for NoGithub {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if refused_over_relay(method, &params) {
                return Err(RpcError::Failed(GITHUB_OVER_RELAY_REFUSAL.into()));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(NoGithub(inner))
}

/// Whether the account relay refuses this call.
pub(crate) fn refused_over_relay(method: &str, params: &serde_json::Value) -> bool {
    method == methods::GITHUB_CLI_STATUS
        || (method == methods::CREATE_REPO
            && params.get("github").is_some_and(|github| !github.is_null()))
}

#[cfg(test)]
#[path = "repo_create_tests.rs"]
mod tests;
