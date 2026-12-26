//! Commit, push and open a pull request from the Changes pane
//! (docs/design/quality-of-life.md, Q9).
//!
//! `DraftCommitMessage` asks the writer model (Settings → General → Commit
//! and PR writing, else the thread naming model, else the chat's own harness)
//! for a message through its text-only path
//! ([`halterio_harness::Harness::run_text`]): no tools, no files, only the
//! diff and the writing policy ([`writing`]) in the prompt.
//! `CommitCheckout` commits the whole working tree the person reviewed (the
//! checksum must still match), then pushes the branch to a branch of the same
//! name and opens a pull request with `gh`, or reuses the branch's open one.
//!
//! Git and `gh` run with the login shell's PATH, so hooks, credential helpers
//! and signing find the same tools they do in a terminal, and with prompts
//! off, so nothing waits on a terminal that isn't there.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use halterio_proto::commit_checkout::{
    CommitCheckoutOutcome, CommitCheckoutRequest, CommitFollowUp, CommitMessageDraft,
    WritingSettings, WritingStyle, is_default_branch_name, uses_conventional_commits,
};
use halterio_proto::session_pull_requests::PullRequestLinkSource;
use halterio_proto::{Chat, HarnessId, SessionStatus};
use tokio::io::AsyncWriteExt;

use crate::diff_sync::capture_diff;
use crate::registry::{HarnessRegistry, TitleSettings};
use crate::repos::{CheckoutIdentity, Repos};
use crate::sessions::SessionsEngine;
use crate::titles::TitleGenerator;
use crate::workspace_host::WorkspaceHost;
use crate::{CheckoutDiffSync, EngineError};

pub mod publish;
pub mod sync;
mod writing;

const RECENT_SUBJECTS: usize = 20;
const DRAFT_TIMEOUT: Duration = Duration::from_secs(90);
const GIT_TIMEOUT: Duration = Duration::from_secs(60);
/// Hooks (lint, tests) and signing can take a while.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(300);
const PUSH_TIMEOUT: Duration = Duration::from_secs(180);
const GH_TIMEOUT: Duration = Duration::from_secs(60);

/// Checkouts with a commit in flight: a double click commits once.
static IN_FLIGHT: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

struct InFlight(String);

impl InFlight {
    fn claim(checkout_id: &str) -> Result<Self, EngineError> {
        let mut set = IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(checkout_id.to_owned()) {
            return Err(EngineError::Other(
                "a commit or pull is already running in this working tree".into(),
            ));
        }
        Ok(Self(checkout_id.to_owned()))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

/// What the commit RPCs need from the engine.
pub struct CommitContext<'a> {
    pub workspace: &'a WorkspaceHost,
    pub repos: &'a Repos,
    pub sessions: &'a SessionsEngine,
    pub diff_sync: &'a CheckoutDiffSync,
    pub registry: &'a HarnessRegistry,
    pub device_id: &'a str,
}

/// [`CommitContext`] holding its own handles, so a commit can run as a task
/// of its own (WA15, docs/design/web-app.md §5.5).
#[derive(Clone)]
pub struct OwnedCommitContext {
    pub workspace: WorkspaceHost,
    pub repos: Repos,
    pub sessions: SessionsEngine,
    pub diff_sync: CheckoutDiffSync,
    pub registry: std::sync::Arc<HarnessRegistry>,
    pub device_id: String,
}

impl OwnedCommitContext {
    pub fn context(&self) -> CommitContext<'_> {
        CommitContext {
            workspace: &self.workspace,
            repos: &self.repos,
            sessions: &self.sessions,
            diff_sync: &self.diff_sync,
            registry: &self.registry,
            device_id: &self.device_id,
        }
    }

    /// [`CommitContext::commit`] in its own task, awaited. Like a discard, a
    /// started commit runs to the end (hooks, push, pull request) when the
    /// call goes away: a closed web tab, a dropped relay or a forwarded
    /// call's deadline. Inside the call, a drop killed `git commit` with the
    /// changes left staged and no commit.
    pub async fn commit_in_task(
        self,
        titles: Option<TitleGenerator>,
        harness: HarnessId,
        request: CommitCheckoutRequest,
        session: Option<String>,
    ) -> Result<CommitCheckoutOutcome, EngineError> {
        tokio::spawn(async move {
            self.context()
                .commit(titles.as_ref(), harness, &request, session)
                .await
        })
        .await
        .map_err(|error| other(format!("commit task failed: {error}")))?
    }
}

/// Who writes a pull request, and how.
struct PullRequestWriter<'a> {
    titles: &'a TitleGenerator,
    selection: TitleSettings,
    harness: HarnessId,
    settings: WritingSettings,
    /// What the session was asked, for the reviewer's context.
    session: Option<String>,
}

impl CommitContext<'_> {
    /// The checkout a commit names: the chat's ([`Self::chat_checkout`]),
    /// else, with no chat (the new-session canvas), the one at `cwd`. Either
    /// way still the one the person opened the dialog on.
    pub async fn request_checkout(
        &self,
        chat_id: &str,
        cwd: Option<&str>,
        checkout_id: &str,
    ) -> Result<CheckoutIdentity, EngineError> {
        if !chat_id.is_empty() {
            return Ok(self.chat_checkout(chat_id, checkout_id).await?.1);
        }
        let cwd = cwd.ok_or_else(|| other("name a chat or a folder to commit in"))?;
        let identity = self.repos.checkout_identity(Path::new(cwd)).await?;
        if identity.id != checkout_id {
            return Err(other(
                "the folder holds another checkout since the confirmation was opened",
            ));
        }
        Ok(identity)
    }

    /// The chat, hosted here, and its checkout, still the one the person
    /// opened the dialog on.
    pub async fn chat_checkout(
        &self,
        chat_id: &str,
        checkout_id: &str,
    ) -> Result<(Chat, CheckoutIdentity), EngineError> {
        let chat = self
            .workspace
            .chat(chat_id)?
            .ok_or_else(|| other("chat not found"))?;
        if chat.device_id != self.device_id {
            return Err(other("chat is not hosted by this device"));
        }
        let cwd = chat
            .cwd
            .as_deref()
            .ok_or_else(|| other("chat has no checkout"))?;
        let identity = self.repos.checkout_identity(Path::new(cwd)).await?;
        if identity.id != checkout_id {
            return Err(other(
                "chat checkout changed since the confirmation was opened",
            ));
        }
        Ok((chat, identity))
    }

    /// Whether a local chat on this exact checkout has a live run. Changing
    /// files under an agent, or committing half of its edit, is never a side
    /// effect of a button.
    pub async fn agent_active(&self, identity: &CheckoutIdentity) -> bool {
        let chats = self.workspace.watch_chats().borrow().clone();
        for candidate in chats {
            if candidate.device_id != self.device_id {
                continue;
            }
            let same_checkout = if candidate.checkout_id.as_deref() == Some(identity.id.as_str()) {
                true
            } else if let Some(cwd) = candidate.cwd.as_deref() {
                self.repos
                    .checkout_identity(Path::new(cwd))
                    .await
                    .is_ok_and(|other| other.id == identity.id)
            } else {
                false
            };
            let live = self
                .sessions
                .session_status(&candidate.id)
                .is_some_and(|session| {
                    matches!(
                        session.status,
                        SessionStatus::Working | SessionStatus::AwaitingInput
                    )
                });
            if same_checkout && live {
                return true;
            }
        }
        false
    }

    /// `DraftCommitMessage`.
    pub async fn draft(
        &self,
        titles: &TitleGenerator,
        harness: HarnessId,
        chat_id: &str,
        cwd: Option<&str>,
        checkout_id: &str,
    ) -> Result<CommitMessageDraft, EngineError> {
        let identity = self.request_checkout(chat_id, cwd, checkout_id).await?;
        let root = identity.root.as_path();
        let snapshot = capture_diff(self.repos, root).await?;
        if snapshot.files.is_empty() {
            return Err(other("there is nothing to commit"));
        }
        let settings = self.registry.writing_settings();
        let selection = self.registry.writer_selection();
        let writer = titles.text_harness(&selection, harness);
        let subjects = recent_subjects(root).await;
        let conventional = settings.style == WritingStyle::ConventionalCommits
            || (settings.style == WritingStyle::RepoConventions
                && uses_conventional_commits(subjects.iter().map(String::as_str)));
        let policy = writing::policy(root, &settings, writer, &subjects).await;
        let branch = (!snapshot.branch.is_empty() && snapshot.branch != "HEAD")
            .then_some(snapshot.branch.as_str());
        let prompt = writing::commit_prompt(
            branch,
            &snapshot.files,
            &snapshot.patch,
            snapshot.truncated,
            &policy,
        );
        let message = titles
            .run_text_model(
                &selection,
                harness,
                writing::COMMIT_SYSTEM,
                &prompt,
                DRAFT_TIMEOUT,
                trimmed,
            )
            .await
            .as_deref()
            .and_then(writing::parse_commit)
            .ok_or_else(|| other("Could not write a commit message. Write one, or try again."))?;
        Ok(CommitMessageDraft {
            message,
            conventional,
        })
    }

    /// `CommitCheckout`. An error means nothing was committed; once the
    /// commit lands, a failed push or pull request comes back in the
    /// outcome's `error`.
    pub async fn commit(
        &self,
        titles: Option<&TitleGenerator>,
        harness: HarnessId,
        request: &CommitCheckoutRequest,
        session: Option<String>,
    ) -> Result<CommitCheckoutOutcome, EngineError> {
        let message = request.message.trim();
        let push_committed = request.push_committed && request.then.pushes();
        if message.is_empty() && !push_committed {
            return Err(other("the commit message is empty"));
        }
        let identity = self
            .request_checkout(
                &request.chat_id,
                request.cwd.as_deref(),
                &request.checkout_id,
            )
            .await?;
        if self.agent_active(&identity).await {
            return Err(other("an agent is active in this working tree"));
        }
        let _claim = InFlight::claim(&identity.id)?;
        let root = identity.root.clone();
        // A push that can't happen stops before the commit, so nothing lands
        // half done (C3's rule, and Q9's: a push never lands on main).
        if request.then.pushes() {
            let branch = current_branch(&root)
                .await
                .ok_or_else(|| other("HEAD is detached, so there is no branch to push"))?;
            let remote = push_remote(&root, &branch).await.ok();
            refuse_default_branch(&root, remote.as_deref(), &branch).await?;
        }
        let committed = commit_tree(
            self.repos,
            &root,
            &request.expected_checksum,
            message,
            push_committed,
        )
        .await;
        // The pane shows the commit at once, whatever came of it.
        self.diff_sync.refresh(&identity.id).await;
        let committed = committed?;
        let branch = committed.branch;
        let mut outcome = CommitCheckoutOutcome {
            sha: committed.sha,
            commit_skipped: !committed.made,
            branch: branch.clone(),
            pushed: false,
            pull_request_url: None,
            pull_request_existed: false,
            error: None,
        };
        if !request.then.pushes() {
            return Ok(outcome);
        }
        let Some(branch) = branch else {
            outcome.error = Some("HEAD is detached, so there is no branch to push".into());
            return Ok(outcome);
        };
        if let Err(error) = push_branch(&root, &branch).await {
            outcome.error = Some(format!("the push failed: {error}"));
            return Ok(outcome);
        }
        outcome.pushed = true;
        self.diff_sync.refresh(&identity.id).await;
        if request.then != CommitFollowUp::PullRequest {
            return Ok(outcome);
        }
        let writer = titles.map(|titles| PullRequestWriter {
            titles,
            selection: self.registry.writer_selection(),
            harness,
            settings: self.registry.writing_settings(),
            session,
        });
        match open_pull_request(writer.as_ref(), &root, &branch, None).await {
            Ok((url, existed)) => {
                // With no chat (the canvas), there is no session to link.
                if !request.chat_id.is_empty()
                    && let Err(error) = self.workspace.link_pull_request(
                        &request.chat_id,
                        &url,
                        PullRequestLinkSource::Created,
                    )
                {
                    tracing::warn!(chat = %request.chat_id, %error, "pull request link failed");
                }
                outcome.pull_request_url = Some(url);
                outcome.pull_request_existed = existed;
            }
            Err(error) => {
                outcome.error = Some(format!("the pull request failed: {error}"));
            }
        }
        Ok(outcome)
    }
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

/// A reply as it came, trimmed: the writing module parses it.
fn trimmed(raw: &str) -> String {
    raw.trim().to_owned()
}

/// `text` cut to at most `max` bytes on a character boundary, and whether it
/// was cut.
fn clip(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// A model reply as a commit message: fences, quotes and a "Commit
/// message:" label dropped, trailing spaces trimmed, at most one blank line
/// in a row.
fn clean_message(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(inner) = text.strip_prefix("```") {
        let inner = inner.split_once('\n').map_or("", |(_, rest)| rest);
        text = inner.strip_suffix("```").unwrap_or(inner).trim();
    }
    for label in ["Commit message:", "commit message:", "Title:"] {
        if let Some(rest) = text.strip_prefix(label) {
            text = rest.trim_start();
        }
    }
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        if line.is_empty() && lines.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    let mut message = lines.join("\n");
    if let Some(first) = lines.first() {
        let trimmed = first.trim_matches(['"', '\'', '`']);
        if trimmed.len() != first.len() {
            message = std::iter::once(trimmed)
                .chain(lines[1..].iter().copied())
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    message
}

/// A plain-text reply or commit message as a title (its first line) and body.
fn split_pull_request(text: &str) -> (String, String) {
    let text = clean_message(text);
    let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
    let title = title.trim_start_matches(['#', ' ']).trim();
    (title.chars().take(120).collect(), body.trim().to_owned())
}

// ---------------------------------------------------------------------------
// Git and gh
// ---------------------------------------------------------------------------

struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

impl Output {
    /// What to tell the person when the command failed: git's own last
    /// lines, which name the hook, the rejection or the missing login.
    fn failure(&self, what: &str) -> EngineError {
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

async fn run(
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

async fn git(root: &Path, args: &[&str]) -> Result<Output, EngineError> {
    run("git", root, args, None, GIT_TIMEOUT).await
}

/// `git config --get`, `None` when unset.
async fn git_config(root: &Path, key: &str) -> Option<String> {
    let output = git(root, &["config", "--get", key]).await.ok()?;
    let value = output.stdout.trim();
    (output.success && !value.is_empty()).then(|| value.to_owned())
}

async fn recent_subjects(root: &Path) -> Vec<String> {
    let count = format!("-n{RECENT_SUBJECTS}");
    match git(root, &["log", &count, "--no-merges", "--format=%s"]).await {
        Ok(output) if output.success => output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Stage everything and commit it, if the working tree is still the one the
/// person reviewed. Returns the new commit and the branch it is on.
#[cfg(test)]
async fn commit_working_tree(
    repos: &Repos,
    root: &Path,
    expected_checksum: &str,
    message: &str,
) -> Result<(String, Option<String>), EngineError> {
    let committed = commit_tree(repos, root, expected_checksum, message, false).await?;
    Ok((committed.sha, committed.branch))
}

/// What [`commit_tree`] left at HEAD.
struct Committed {
    sha: String,
    branch: Option<String>,
    /// False when the tree was clean and `allow_clean` let it through.
    made: bool,
}

/// [`commit_working_tree`], or with `allow_clean` and a clean tree that is
/// still the one reviewed, HEAD as it is.
async fn commit_tree(
    repos: &Repos,
    root: &Path,
    expected_checksum: &str,
    message: &str,
    allow_clean: bool,
) -> Result<Committed, EngineError> {
    let snapshot = capture_diff(repos, root).await?;
    if snapshot.checksum != expected_checksum {
        return Err(other(
            "the working tree changed since you opened the commit dialog",
        ));
    }
    if snapshot.files.is_empty() {
        if !allow_clean {
            return Err(other("there is nothing to commit"));
        }
        let head = git(root, &["rev-parse", "HEAD"]).await?;
        if !head.success {
            return Err(head.failure("git rev-parse"));
        }
        return Ok(Committed {
            sha: head.stdout.trim().to_owned(),
            branch: current_branch(root).await,
            made: false,
        });
    }
    if message.is_empty() {
        return Err(other("the commit message is empty"));
    }
    let added = git(root, &["add", "--all"]).await?;
    if !added.success {
        return Err(added.failure("git add"));
    }
    let committed = run(
        "git",
        root,
        &["commit", "--file=-"],
        Some(message.as_bytes()),
        COMMIT_TIMEOUT,
    )
    .await?;
    if !committed.success {
        return Err(committed.failure("git commit"));
    }
    let head = git(root, &["rev-parse", "HEAD"]).await?;
    if !head.success {
        return Err(head.failure("git rev-parse"));
    }
    Ok(Committed {
        sha: head.stdout.trim().to_owned(),
        branch: current_branch(root).await,
        made: true,
    })
}

/// The branch HEAD is on, `None` when detached.
async fn current_branch(root: &Path) -> Option<String> {
    git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .ok()
        .filter(|output| output.success)
        .map(|output| output.stdout.trim().to_owned())
        .filter(|branch| !branch.is_empty())
}

/// Refuse to push the default branch: `main` and `master` by name, and
/// whatever `remote`'s `HEAD` points at. Pushes always name the branch on
/// both sides, so this is the one way a push could land on it.
async fn refuse_default_branch(
    root: &Path,
    remote: Option<&str>,
    branch: &str,
) -> Result<(), EngineError> {
    let mut protected = is_default_branch_name(branch);
    if !protected && let Some(remote) = remote {
        let head = format!("refs/remotes/{remote}/HEAD");
        let prefix = format!("{remote}/");
        protected = git(root, &["symbolic-ref", "--quiet", "--short", &head])
            .await
            .ok()
            .filter(|output| output.success)
            .is_some_and(|output| output.stdout.trim().strip_prefix(&prefix) == Some(branch));
    }
    if protected {
        return Err(other(format!(
            "Halterio never pushes the default branch ({branch}); commit only, or move the work to a branch of its own"
        )));
    }
    Ok(())
}

/// The remote `branch` pushes to, the way git picks it: the branch's
/// pushRemote, `remote.pushDefault`, the branch's remote, then `origin` or
/// the only remote.
async fn push_remote(root: &Path, branch: &str) -> Result<String, EngineError> {
    for key in [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_owned(),
        format!("branch.{branch}.remote"),
    ] {
        if let Some(remote) = git_config(root, &key).await.filter(|r| r != ".") {
            return Ok(remote);
        }
    }
    let remotes = git(root, &["remote"]).await?;
    let remotes: Vec<&str> = remotes.stdout.lines().map(str::trim).collect();
    if remotes.contains(&"origin") {
        return Ok("origin".into());
    }
    match remotes.as_slice() {
        [only] if !only.is_empty() => Ok((*only).to_owned()),
        [] | [_] => Err(other("this repository has no remote to push to")),
        _ => Err(other(
            "this repository has several remotes and none is set for pushing; set remote.pushDefault",
        )),
    }
}

/// Push `branch` to the branch of the same name on its push remote, and
/// track it there when it tracked something else (a worktree branch made
/// from `origin/main` must never push to `main`). Never forces.
async fn push_branch(root: &Path, branch: &str) -> Result<(), EngineError> {
    push_branch_with(root, branch, &[]).await
}

/// [`push_branch`] with git options of its own (`-c name=value`).
async fn push_branch_with(root: &Path, branch: &str, options: &[&str]) -> Result<(), EngineError> {
    let remote = push_remote(root, branch).await?;
    refuse_default_branch(root, Some(&remote), branch).await?;
    let tracks_same_name = git_config(root, &format!("branch.{branch}.remote"))
        .await
        .as_deref()
        == Some(remote.as_str())
        && git_config(root, &format!("branch.{branch}.merge"))
            .await
            .as_deref()
            == Some(format!("refs/heads/{branch}").as_str());
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let mut args = options.to_vec();
    args.push("push");
    if !tracks_same_name {
        args.push("--set-upstream");
    }
    args.extend([remote.as_str(), refspec.as_str()]);
    let pushed = run("git", root, &args, None, PUSH_TIMEOUT).await?;
    if !pushed.success {
        return Err(pushed.failure("git push"));
    }
    Ok(())
}

async fn gh(root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Output, EngineError> {
    run("gh", root, args, stdin, GH_TIMEOUT).await
}

/// The branch's open pull request, or a new one written by the chat's
/// harness. Returns its URL and whether it already existed.
async fn open_pull_request(
    writer: Option<&PullRequestWriter<'_>>,
    root: &Path,
    branch: &str,
    footer: Option<&str>,
) -> Result<(String, bool), EngineError> {
    let open = gh(
        root,
        &[
            "pr", "list", "--head", branch, "--state", "open", "--limit", "1", "--json", "url",
        ],
        None,
    )
    .await?;
    if !open.success {
        return Err(open.failure("gh pr list"));
    }
    let existing: Vec<serde_json::Value> =
        serde_json::from_str(open.stdout.trim()).unwrap_or_default();
    if let Some(url) = existing
        .first()
        .and_then(|pr| pr["url"].as_str())
        .filter(|url| url.starts_with("https://"))
    {
        return Ok((url.to_owned(), true));
    }

    let base = default_branch(root).await;
    let remote = push_remote(root, branch).await.ok();
    let base_ref = match (&remote, &base) {
        (Some(remote), Some(base)) => {
            let candidate = format!("{remote}/{base}");
            git(root, &["rev-parse", "--verify", "--quiet", &candidate])
                .await
                .is_ok_and(|output| output.success)
                .then_some(candidate)
        }
        _ => None,
    };
    let (title, mut body) =
        pull_request_text(writer, root, base.as_deref(), base_ref.as_deref(), branch).await?;
    if let Some(footer) = footer {
        body = format!("{}\n\n{footer}", body.trim_end())
            .trim_start()
            .to_owned();
    }

    let mut args = vec![
        "pr",
        "create",
        "--title",
        title.as_str(),
        "--body-file",
        "-",
    ];
    if let Some(base) = &base {
        args.extend(["--base", base.as_str()]);
    }
    let created = gh(root, &args, Some(body.as_bytes())).await?;
    if !created.success {
        return Err(created.failure("gh pr create"));
    }
    created
        .stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("https://"))
        .map(|url| (url.to_owned(), false))
        .ok_or_else(|| other("gh pr create printed no pull request URL"))
}

async fn default_branch(root: &Path) -> Option<String> {
    let output = gh(
        root,
        &[
            "repo",
            "view",
            "--json",
            "defaultBranchRef",
            "--jq",
            ".defaultBranchRef.name",
        ],
        None,
    )
    .await
    .ok()?;
    let name = output.stdout.trim();
    (output.success && !name.is_empty()).then(|| name.to_owned())
}

/// The pull request's title and body: written by the writer model from the
/// branch's commits and diff, the repo's template and the session's requests,
/// under the writing policy; or, when that fails, the latest commit's own
/// subject and body.
async fn pull_request_text(
    writer: Option<&PullRequestWriter<'_>>,
    root: &Path,
    base_branch: Option<&str>,
    base_ref: Option<&str>,
    head_branch: &str,
) -> Result<(String, String), EngineError> {
    if let Some(writer) = writer
        && let Some(text) = write_pull_request(writer, root, base_branch, base_ref, head_branch)
            .await
            .as_deref()
            .and_then(writing::parse_pull_request)
    {
        return Ok(text);
    }
    let latest = git(root, &["log", "-n1", "--format=%s%n%n%b"]).await?;
    let (title, body) = split_pull_request(&latest.stdout);
    if title.is_empty() {
        return Err(other("could not write a pull request title"));
    }
    Ok((title, body))
}

/// A git command's output, or nothing when it failed.
async fn git_text(root: &Path, args: &[&str]) -> String {
    git(root, args)
        .await
        .ok()
        .filter(|output| output.success)
        .map(|output| output.stdout)
        .unwrap_or_default()
}

/// The writer model's raw reply for the pull request, `None` when it wrote
/// nothing.
async fn write_pull_request(
    writer: &PullRequestWriter<'_>,
    root: &Path,
    base_branch: Option<&str>,
    base_ref: Option<&str>,
    head_branch: &str,
) -> Option<String> {
    let (commits, stat, patch) = match base_ref {
        Some(base) => {
            let log = format!("{base}..HEAD");
            let diff = format!("{base}...HEAD");
            (
                git_text(
                    root,
                    &["log", "--no-merges", "-n30", "--format=%s%n%n%b%n---", &log],
                )
                .await,
                git_text(root, &["diff", "--stat=120", &diff]).await,
                git_text(root, &["diff", &diff]).await,
            )
        }
        None => (
            git_text(root, &["log", "-n1", "--format=%s%n%n%b"]).await,
            git_text(root, &["show", "--stat=120", "--format=", "HEAD"]).await,
            git_text(root, &["show", "--format=", "HEAD"]).await,
        ),
    };
    let template = if writer.settings.follow_pull_request_templates {
        writing::pull_request_template(root, base_ref.unwrap_or("HEAD")).await
    } else {
        None
    };
    let subjects = recent_subjects(root).await;
    let harness = writer
        .titles
        .text_harness(&writer.selection, writer.harness);
    let policy = writing::policy(root, &writer.settings, harness, &subjects).await;
    let input = writing::PullRequestInput {
        base_branch: base_branch.unwrap_or("(the default branch)").to_owned(),
        head_branch: head_branch.to_owned(),
        commits,
        stat,
        patch,
        template,
        session: writer.session.clone(),
    };
    let prompt = writing::pull_request_prompt(&input, &policy);
    writer
        .titles
        .run_text_model(
            &writer.selection,
            writer.harness,
            writing::PULL_REQUEST_SYSTEM,
            &prompt,
            DRAFT_TIMEOUT,
            trimmed,
        )
        .await
}

#[cfg(test)]
#[path = "commit_checkout_tests.rs"]
mod tests;
