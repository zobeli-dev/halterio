//! Continue on another computer (DAN-130): an idle session with a clean,
//! pushed checkout goes on as a new session on another computer, on the same
//! commit. The original stays where it is, and each session links to the
//! other ([`crate::ChatLink`]).
//!
//! Every refusal and its sentence is here, so the computers involved and the
//! apps say the same thing. A refusal is data ([`ContinuationRefusal`]), not
//! an `RpcError`: the dialog picks its button by the code. Each sentence is
//! one line, starts with a capital and stays under [`MAX_SENTENCE_CHARS`],
//! so the apps keep it as written.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{Chat, ChatConfig, ChatLink, HarnessId, SandboxLevel};

/// The most history one call carries, as serialized entries. A plain relay
/// call is one WebSocket message, and the edge closes those at 1 MiB.
pub const MAX_HISTORY_BYTES: usize = 900 * 1024;
/// One entry over this is clipped with a marker.
pub const MAX_ENTRY_BYTES: usize = 128 * 1024;
/// Past this the apps take a message for a technical one.
pub const MAX_SENTENCE_CHARS: usize = 240;

/// `PrepareChatContinuation`'s parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareChatContinuationRequest {
    pub chat_id: String,
    /// The commit the first check found: another one refuses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_commit: Option<String>,
    /// Send the entries along.
    #[serde(default)]
    pub history: bool,
}

/// What the source says about a session that can go on elsewhere.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuationPlan {
    pub chat_id: String,
    pub device_id: String,
    pub device_name: String,
    pub title: String,
    /// The source's settings, without its account: that names a sign-in on
    /// the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ChatConfig>,
    /// The level the source's engine holds the session to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_at: Option<SandboxLevel>,
    /// The checkout's top folder, spelled as `cwd` is.
    pub root: String,
    /// The session's folder: `root` or below it.
    pub cwd: String,
    /// `cwd` below `root`, with forward slashes. `None` at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder: Option<String>,
    /// `None` when HEAD is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub commit: String,
    /// `origin`, without credentials.
    pub origin_url: String,
    /// `owner/name` when `origin` is on github.com, SSH aliases resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_repo: Option<String>,
    /// An open pull request linked to the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
    #[serde(default)]
    pub submodules: bool,
    /// Files on disk whose changes git was told to ignore (assume-unchanged,
    /// skip-worktree), so no status shows them.
    #[serde(default)]
    pub hidden_edits: u32,
}

/// The agent a session runs and the access it has: what the person is shown
/// before they continue it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunsAs {
    pub harness: HarnessId,
    pub sandbox: SandboxLevel,
}

impl RunsAs {
    /// Whether a session that runs as `now` still is what was shown: the
    /// same agent, with no more access.
    pub fn covers(self, now: Self) -> bool {
        self.harness == now.harness && self.sandbox.narrowest(now.sandbox) == now.sandbox
    }
}

impl ContinuationPlan {
    /// What the new session will run as. A session with no settings of its
    /// own runs Claude Code with Full access.
    pub fn runs_as(&self) -> RunsAs {
        let (harness, asked) = self.config.as_ref().map_or(
            (HarnessId::ClaudeCode, SandboxLevel::DangerFullAccess),
            |config| (config.harness, config.sandbox),
        );
        RunsAs {
            harness,
            sandbox: self.held_at.map_or(asked, |held| held.narrowest(asked)),
        }
    }

    /// What to ask the other computer for. A Cloud computer's GitHub access
    /// covers only the https address, so there it is `None` when `origin`
    /// isn't on github.com.
    pub fn for_target(&self, cloud: bool) -> Option<PrepareContinuationTargetRequest> {
        let origin_url = if cloud {
            crate::cloud_chats::github_clone_url(self.github_repo.as_deref()?)?
        } else {
            self.origin_url.clone()
        };
        Some(PrepareContinuationTargetRequest {
            origin_url,
            github_repo: self.github_repo.clone(),
            subfolder: self.subfolder.clone(),
            commit: self.commit.clone(),
        })
    }

    /// The session as the other computer is told about it.
    pub fn as_source(&self, omitted: u32) -> ContinuationSourceSession {
        ContinuationSourceSession {
            chat_id: self.chat_id.clone(),
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            title: self.title.clone(),
            root: self.root.clone(),
            cwd: self.cwd.clone(),
            branch: self.branch.clone(),
            omitted,
        }
    }
}

/// `PrepareContinuationTarget`'s parameters: which project, and the commit
/// that has to be there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareContinuationTargetRequest {
    /// The source's `origin`, without credentials.
    pub origin_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_repo: Option<String>,
    /// The session's folder below the repository's top, with forward slashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder: Option<String>,
    pub commit: String,
}

/// The target has the project, and in it the commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuationTargetReady {
    pub space_id: String,
    /// The repository's top folder.
    pub repo_path: String,
}

/// The original session, as text for the new one: the target shows it and
/// quotes it, and looks nothing up by it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContinuationSourceSession {
    pub chat_id: String,
    pub device_id: String,
    pub device_name: String,
    pub title: String,
    pub root: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Earlier messages that didn't fit in `entries`.
    pub omitted: u32,
}

/// `StartChatContinuation`'s parameters. With `existing_only`, only
/// `chat_id` and `from.chat_id` count.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartChatContinuationRequest {
    /// The new session's id, a UUID the orchestrator made for this target.
    pub chat_id: String,
    pub space_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subfolder: Option<String>,
    pub commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<ChatConfig>,
    /// The level the source's engine held the session to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_at: Option<SandboxLevel>,
    /// The original's title; the new session's gets “(continued)”.
    pub title: String,
    pub from: ContinuationSourceSession,
    /// The conversation, as the session doc's entries. The target reads them
    /// strictly, so one it doesn't know refuses instead of vanishing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<serde_json::Value>,
    /// Only say whether the session exists. After a "no", a start with this
    /// id that arrives late is refused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub existing_only: bool,
}

/// The new session; `None` only for `existing_only`, when there is none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartChatContinuationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Chat>,
}

/// `ContinueChat`'s parameters: which session, and the computer that goes on
/// with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContinueChatRequest {
    pub chat_id: String,
    /// Not `targetDeviceId`, which would send the call itself there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_device_id: Option<String>,
    /// A Cloud computer by its `CloudComputers` id, paired with this
    /// computer or not. It wins over `to_device_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_computer_id: Option<String>,
    /// `Continue anyway`: forget an earlier attempt whose computer doesn't
    /// answer ([`RefusalCode::Unfinished`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub start_over: bool,
    /// What the dialog said it runs as. The session's computer is asked
    /// again after the click, and another agent or more access refuses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<RunsAs>,
}

/// The new session. With `linked` false the original has no link to it
/// ([`not_linked`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuedChat {
    pub chat: Chat,
    pub linked: bool,
    /// Asking again repeats only the link. Not when the original's computer
    /// refused it: asking again starts another continuation then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub link_again: bool,
}

/// `PrepareChatContinuation`'s answer, for whoever only passes the entries
/// on: reading them would lose what this build doesn't know.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedChatContinuation {
    pub plan: ContinuationPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    pub omitted: u32,
}

/// What each call of a continuation answers: its own result, or `{refusal}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ContinuationAnswer<T> {
    // First: every result with only optional fields reads a refusal too.
    Refused { refusal: ContinuationRefusal },
    Done(T),
}

impl<T> ContinuationAnswer<T> {
    pub fn into_result(self) -> Result<T, ContinuationRefusal> {
        match self {
            Self::Refused { refusal } => Err(refusal),
            Self::Done(done) => Ok(done),
        }
    }
}

impl<T> From<Result<T, ContinuationRefusal>> for ContinuationAnswer<T> {
    fn from(answer: Result<T, ContinuationRefusal>) -> Self {
        match answer {
            Ok(done) => Self::Done(done),
            Err(refusal) => Self::Refused { refusal },
        }
    }
}

/// Why a session can't continue. The number is the check's in
/// docs/design/continue-on-another-computer.md §5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefusalCode {
    /// 1
    SameComputer,
    /// 2
    SourceOffline,
    /// 3
    SourceTooOld,
    /// 4
    NotItsOwnSession,
    /// 5
    WaitingForAnswer,
    /// 6
    Working,
    /// 7
    QueuedMessage,
    /// 8
    Watching,
    /// 9
    ActiveGoal,
    /// 10
    AboutToRetry,
    /// 11
    FixingChecks,
    /// 12
    SideChatWorking,
    /// 13
    AutomationMessages,
    /// 14
    NothingYet,
    /// 15
    FolderGone,
    /// 16
    NotGit,
    /// 17
    NoCommits,
    /// 18
    GitInProgress,
    /// 19
    Uncommitted,
    /// 19b
    UncommittedWhileShared,
    /// 20
    FolderNotCommitted,
    /// 21
    NoOrigin,
    /// 22
    OriginUnreachable,
    /// 23
    NotPushed,
    /// 24
    TargetOffline,
    /// 25
    CloudComputer,
    /// 26
    TargetTooOld,
    /// 27
    NotAllowedThere,
    /// 28
    AgentNotInstalled,
    /// 29
    AgentTurnedOff,
    /// 30
    AgentSignedOut,
    /// 31
    AgentUnknown,
    /// 32
    LevelNotHeld,
    /// 33
    NotOnGithub,
    /// 34
    CloneFailed,
    /// 35, the fetch failed.
    FetchFailed,
    /// 35, fetched and not found.
    CommitNotFound,
    /// A git command on the source failed, which never counts as clean.
    CheckoutUnreadable,
    /// §2: an earlier attempt whose computer doesn't answer.
    Unfinished,
    /// §6
    WorktreeFailed,
    /// §6: anything else that kept the target from making the session.
    StartFailed,
    /// §8: a second click.
    AlreadyContinuing,
    /// §8: the commit moved between the checks.
    CheckoutChanged,
    /// §8: another agent or more access than the dialog showed.
    RunChanged,
    /// 34: the project takes longer to get there than one call may.
    StillGettingProject,
    /// A computer's answer has something this build doesn't know.
    NewerThere,
    /// Written by a newer build.
    #[serde(other)]
    Unknown,
}

/// Who can commit and push, on a refusal that needs it
/// ([`RefusalCode::Uncommitted`], [`RefusalCode::NotPushed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PushBy {
    /// The session's agent.
    Agent,
    /// The session's agent, but other sessions use the folder: it must not
    /// switch branches, and asks before it commits what isn't its own.
    AgentInSharedFolder,
    /// Only the person ([`AGENT_CANT_PUSH`]): the session is Read only or
    /// held to a level.
    #[serde(other)]
    Person,
}

/// In place of the button that asks the agent to commit and push.
pub const AGENT_CANT_PUSH: &str = "This session’s agent isn’t allowed to push. Commit and push the changes yourself, then continue.";

/// Why the session didn't continue, for the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinuationRefusal {
    pub code: RefusalCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushBy>,
}

/// Longest a computer's or an agent's name is in a sentence.
const NAME_CHARS: usize = 40;
/// Longest a title, a branch or what a watcher waits on is.
const TITLE_CHARS: usize = 60;

/// `text` on one line, cut at `max` characters.
fn one_line(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// A computer's name inside a sentence.
fn computer(name: &str) -> String {
    let name = one_line(name, NAME_CHARS);
    if name.is_empty() {
        "that computer".into()
    } else {
        name
    }
}

/// `name` at the start of a sentence. One that doesn't start with a capital
/// (“iMac”, “opencode”) says what it is first: the apps take a sentence that
/// starts small for a technical error.
fn lead(noun: &str, name: String) -> String {
    if name.chars().next().is_some_and(char::is_uppercase) {
        name
    } else {
        format!("The {noun} “{name}”")
    }
}

fn computer_lead(name: &str) -> String {
    let name = one_line(name, NAME_CHARS);
    if name.is_empty() {
        "That computer".into()
    } else {
        lead("computer", name)
    }
}

fn agent(harness: HarnessId) -> String {
    // One Halterio doesn't sign in to has no name there.
    let name = if crate::providers::signs_in(harness) {
        crate::providers::provider_name(harness)
    } else {
        harness.as_str()
    };
    one_line(name, NAME_CHARS)
}

fn agent_lead(harness: HarnessId) -> String {
    lead("agent", agent(harness))
}

/// A level, as the pickers name it.
fn level(level: SandboxLevel) -> &'static str {
    match level {
        SandboxLevel::DangerFullAccess => "Full access",
        level => crate::run_errors::level_mode(level),
    }
}

/// `before`, then what git said, as one line with the room that is left.
fn with_reason(before: String, raw: &str) -> String {
    let room = (MAX_SENTENCE_CHARS - 1).saturating_sub(before.chars().count() + 1);
    let mut reason = one_line(&reason(raw), room);
    if !reason.ends_with(['.', '!', '?', '…']) {
        reason = one_line(&reason, room.saturating_sub(1));
        if !reason.ends_with('…') {
            reason.push('.');
        }
    }
    format!("{before} {reason}")
}

/// The line of a command's output that says what went wrong, without git's
/// own prefixes and without credentials.
pub fn reason(raw: &str) -> String {
    const PREFIXES: [&str; 5] = ["git: ", "fatal: ", "error: ", "remote: ", "ERROR: "];
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let line = lines
        .iter()
        .find(|line| line.contains("fatal: ") || line.contains("error: "))
        .or(lines.last());
    let Some(mut line) = line.copied() else {
        return "it didn’t say why".into();
    };
    while let Some(rest) = PREFIXES.iter().find_map(|prefix| line.strip_prefix(prefix)) {
        line = rest.trim_start();
    }
    without_userinfo(line)
}

/// `scheme://user:token@host` as `scheme://host`, anywhere in `text`.
fn without_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '\'' | '"'))
            .unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(user) => &after[user + 1..],
            None => after,
        };
    }
    out.push_str(rest);
    out
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// The sentences, in the order of the checks.
impl ContinuationRefusal {
    fn new(code: RefusalCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            push: None,
        }
    }

    // ── the source ──────────────────────────────────────────────────────

    pub fn same_computer() -> Self {
        Self::new(
            RefusalCode::SameComputer,
            "Pick another computer to continue on.",
        )
    }

    pub fn source_offline(source: &str) -> Self {
        Self::new(RefusalCode::SourceOffline, offline(source))
    }

    pub fn source_too_old(source: &str) -> Self {
        Self::new(
            RefusalCode::SourceTooOld,
            format!(
                "{}’s Halterio is too old to continue sessions elsewhere. Update it, then try again.",
                computer_lead(source)
            ),
        )
    }

    pub fn not_its_own_session() -> Self {
        Self::new(
            RefusalCode::NotItsOwnSession,
            "Only a session of its own can continue on another computer, not a side chat or a bug in the Hive.",
        )
    }

    pub fn waiting_for_answer() -> Self {
        Self::new(
            RefusalCode::WaitingForAnswer,
            "This session is waiting for your answer. Answer it or stop it, then continue it.",
        )
    }

    pub fn working() -> Self {
        Self::new(
            RefusalCode::Working,
            "This session is still working. Wait for it to finish or stop it, then continue it.",
        )
    }

    pub fn queued_message() -> Self {
        Self::new(
            RefusalCode::QueuedMessage,
            "This session has a queued or scheduled message. Send it or remove it, then continue.",
        )
    }

    pub fn watching(on: &str) -> Self {
        let on = one_line(on.trim_end_matches('.'), TITLE_CHARS);
        Self::new(
            RefusalCode::Watching,
            format!("This session is waiting on {on}. Dismiss that wait, then continue."),
        )
    }

    pub fn active_goal() -> Self {
        Self::new(
            RefusalCode::ActiveGoal,
            "This session has an active goal. Pause it, then continue.",
        )
    }

    pub fn about_to_retry() -> Self {
        Self::new(
            RefusalCode::AboutToRetry,
            "This session is about to try again by itself. Cancel that, then continue.",
        )
    }

    pub fn fixing_checks(pull_request: u64) -> Self {
        Self::new(
            RefusalCode::FixingChecks,
            format!(
                "Pull request #{pull_request} has “Fix failing checks” on. Turn it off, then continue."
            ),
        )
    }

    pub fn side_chat_working() -> Self {
        Self::new(
            RefusalCode::SideChatWorking,
            "A side chat of this session is still working and may report back. Wait for it or stop it, then continue.",
        )
    }

    pub fn automation_messages(automation: &str) -> Self {
        Self::new(
            RefusalCode::AutomationMessages,
            format!(
                "The automation “{}” sends messages to this session. Turn it off, then continue.",
                one_line(automation, TITLE_CHARS)
            ),
        )
    }

    pub fn nothing_yet() -> Self {
        Self::new(
            RefusalCode::NothingYet,
            "There’s nothing to continue yet. Send a message first.",
        )
    }

    pub fn folder_gone() -> Self {
        Self::new(
            RefusalCode::FolderGone,
            "This session’s folder is gone, so there’s no commit to continue from.",
        )
    }

    pub fn not_git() -> Self {
        Self::new(
            RefusalCode::NotGit,
            "This session’s folder isn’t a git repository, so another computer can’t get its files.",
        )
    }

    pub fn no_commits() -> Self {
        Self::new(
            RefusalCode::NoCommits,
            "This repository has no commits yet. Commit and push first.",
        )
    }

    /// `operation`: "rebase", "merge".
    pub fn git_in_progress(operation: &str) -> Self {
        Self::new(
            RefusalCode::GitInProgress,
            format!(
                "This checkout is in the middle of a {operation}. Finish it or abort it, then continue."
            ),
        )
    }

    pub fn uncommitted(files: usize, push: PushBy) -> Self {
        let message = if files == 1 {
            "This checkout has uncommitted changes in 1 file. Commit and push them first.".into()
        } else {
            format!(
                "This checkout has uncommitted changes in {files} files. Commit and push them first."
            )
        };
        Self {
            push: Some(push),
            ..Self::new(RefusalCode::Uncommitted, message)
        }
    }

    pub fn uncommitted_while_shared(other_session: &str) -> Self {
        Self::new(
            RefusalCode::UncommittedWhileShared,
            format!(
                "This checkout has uncommitted changes, and “{}” is still working in it. Wait for it to finish, then continue.",
                one_line(other_session, TITLE_CHARS)
            ),
        )
    }

    pub fn folder_not_committed() -> Self {
        Self::new(
            RefusalCode::FolderNotCommitted,
            "This session’s folder isn’t part of its commit, so another computer can’t get it.",
        )
    }

    pub fn no_origin() -> Self {
        Self::new(
            RefusalCode::NoOrigin,
            "This project has no origin remote, so another computer can’t get its commit.",
        )
    }

    pub fn origin_unreachable(source: &str) -> Self {
        Self::new(
            RefusalCode::OriginUnreachable,
            format!(
                "Couldn’t check whether this commit is on origin. See if you can fetch from it on {}, then try again.",
                computer(source)
            ),
        )
    }

    /// `branch` is `None` when HEAD is detached.
    pub fn not_pushed(branch: Option<&str>, commits: u64, push: PushBy) -> Self {
        let message = match branch {
            None => "This commit isn’t on origin yet. Push it on a branch first.".into(),
            Some(branch) => {
                let branch = one_line(branch, TITLE_CHARS);
                if commits == 1 {
                    format!("Branch {branch} has 1 commit that isn’t on origin yet. Push it first.")
                } else {
                    format!(
                        "Branch {branch} has {commits} commits that aren’t on origin yet. Push them first."
                    )
                }
            }
        };
        Self {
            push: Some(push),
            ..Self::new(RefusalCode::NotPushed, message)
        }
    }

    pub fn checkout_unreadable(raw: &str) -> Self {
        Self::new(
            RefusalCode::CheckoutUnreadable,
            with_reason("Couldn’t read this session’s checkout:".into(), raw),
        )
    }

    // ── the target ──────────────────────────────────────────────────────

    pub fn target_offline(target: &str) -> Self {
        Self::new(RefusalCode::TargetOffline, offline(target))
    }

    /// `message` is one of [`crate::cloud_chats`]' own.
    pub fn cloud_computer(message: impl Into<String>) -> Self {
        Self::new(RefusalCode::CloudComputer, message)
    }

    pub fn target_too_old(target: &str) -> Self {
        Self::new(
            RefusalCode::TargetTooOld,
            format!(
                "{}’s Halterio is too old to continue sessions. Update it, then try again.",
                computer_lead(target)
            ),
        )
    }

    pub fn not_allowed_there(target: &str) -> Self {
        let target = computer(target);
        Self::new(
            RefusalCode::NotAllowedThere,
            format!(
                "This computer isn’t allowed to start sessions in projects on {target}. Allow it in Settings on {target}, then try again."
            ),
        )
    }

    /// The same, on the session's own computer: the plan reads its
    /// conversation and its checkout.
    pub fn not_allowed_on_source(source: &str) -> Self {
        let source = computer(source);
        Self::new(
            RefusalCode::NotAllowedThere,
            format!(
                "This computer isn’t allowed to read sessions and projects on {source}. Allow it in Settings on {source}, then try again."
            ),
        )
    }

    pub fn agent_not_installed(harness: HarnessId, target: &str) -> Self {
        Self::new(
            RefusalCode::AgentNotInstalled,
            format!(
                "{} isn’t installed on {}. Install it there, then try again.",
                agent_lead(harness),
                computer(target)
            ),
        )
    }

    pub fn agent_turned_off(harness: HarnessId, target: &str) -> Self {
        Self::new(
            RefusalCode::AgentTurnedOff,
            format!(
                "{} is turned off on {}. Turn it on in Settings → Providers, then try again.",
                agent_lead(harness),
                computer(target)
            ),
        )
    }

    pub fn agent_signed_out(harness: HarnessId, target: &str) -> Self {
        Self::new(
            RefusalCode::AgentSignedOut,
            format!(
                "{} isn’t signed in on {}. Sign in there, then try again.",
                agent_lead(harness),
                computer(target)
            ),
        )
    }

    pub fn agent_unknown(harness: HarnessId, target: &str) -> Self {
        Self::new(
            RefusalCode::AgentUnknown,
            format!(
                "Couldn’t check whether {} is signed in on {}. Try again in a moment.",
                agent(harness),
                computer(target)
            ),
        )
    }

    /// `held`: the engine holds the session to `at`, so its access can't be
    /// changed.
    pub fn level_not_held(harness: HarnessId, at: SandboxLevel, target: &str, held: bool) -> Self {
        let (agent, level, target) = (agent_lead(harness), level(at), computer(target));
        Self::new(
            RefusalCode::LevelNotHeld,
            if held {
                format!(
                    "{agent} can’t hold {level} on {target}, and this session has to stay at it. Pick another computer."
                )
            } else {
                format!(
                    "{agent} can’t hold {level} on {target}. Change this session’s access, or pick another computer."
                )
            },
        )
    }

    pub fn not_on_github(target: &str) -> Self {
        Self::new(
            RefusalCode::NotOnGithub,
            format!(
                "{} can only get projects from GitHub, and this one’s origin is somewhere else.",
                computer_lead(target)
            ),
        )
    }

    pub fn clone_failed(target: &str, raw: &str) -> Self {
        Self::new(
            RefusalCode::CloneFailed,
            with_reason(
                format!(
                    "{} doesn’t have this project and couldn’t clone it:",
                    computer_lead(target)
                ),
                raw,
            ),
        )
    }

    /// The clone goes on there after the call that asked for it gave up.
    pub fn still_getting_project(target: &str) -> Self {
        Self::new(
            RefusalCode::StillGettingProject,
            format!(
                "{} is still getting this project. Try again in a few minutes.",
                computer_lead(target)
            ),
        )
    }

    pub fn fetch_failed(target: &str, raw: &str) -> Self {
        Self::new(
            RefusalCode::FetchFailed,
            with_reason(
                format!(
                    "{} couldn’t fetch this project from origin:",
                    computer_lead(target)
                ),
                raw,
            ),
        )
    }

    pub fn commit_not_found(target: &str, commit: &str) -> Self {
        Self::new(
            RefusalCode::CommitNotFound,
            format!(
                "{} fetched this project, but commit {} isn’t there.",
                computer_lead(target),
                short(commit)
            ),
        )
    }

    pub fn worktree_failed(commit: &str, target: &str, raw: &str) -> Self {
        Self::new(
            RefusalCode::WorktreeFailed,
            with_reason(
                format!(
                    "Couldn’t make a worktree on commit {} on {}:",
                    short(commit),
                    computer(target)
                ),
                raw,
            ),
        )
    }

    pub fn start_failed(target: &str, raw: &str) -> Self {
        Self::new(
            RefusalCode::StartFailed,
            with_reason(
                format!("Couldn’t start the new session on {}:", computer(target)),
                raw,
            ),
        )
    }

    // ── the attempt ─────────────────────────────────────────────────────

    /// The button `Continue anyway` drops the earlier attempt.
    pub fn unfinished(target: &str) -> Self {
        let target = computer(target);
        Self::new(
            RefusalCode::Unfinished,
            format!(
                "The connection to {target} dropped while this session was being continued there, so it may already exist. Connect to {target}, then try again."
            ),
        )
    }

    pub fn already_continuing() -> Self {
        Self::new(
            RefusalCode::AlreadyContinuing,
            "This session is already being continued. Wait for that to finish.",
        )
    }

    pub fn checkout_changed() -> Self {
        Self::new(
            RefusalCode::CheckoutChanged,
            "This session’s checkout changed while it was being continued. Try again.",
        )
    }

    pub fn run_changed() -> Self {
        Self::new(
            RefusalCode::RunChanged,
            "This session’s agent or access changed while it was being continued. Check them, then try again.",
        )
    }

    /// `name`, either computer, answered with something this build can't
    /// read.
    pub fn newer_there(name: &str) -> Self {
        Self::new(
            RefusalCode::NewerThere,
            format!(
                "{}’s Halterio is newer than the one here. Update Halterio on this computer, then try again.",
                computer_lead(name)
            ),
        )
    }

    /// Why the session's own computer, `source`, couldn't be asked, when
    /// there is a sentence for it. `error` is an `RpcError`'s text.
    pub fn from_source_error(source: &str, error: &str) -> Option<Self> {
        match CallFailure::of(error) {
            CallFailure::TooOld => Some(Self::source_too_old(source)),
            CallFailure::NotAllowed => Some(Self::not_allowed_on_source(source)),
            CallFailure::Late | CallFailure::Lost => Some(Self::source_offline(source)),
            CallFailure::BadParams | CallFailure::Other => None,
        }
    }
}

/// How a call to one of the computers failed, read from its words: an error
/// that came through another computer (a WSL distro behind its Windows) is
/// only text by the time it is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallFailure {
    /// Its engine doesn't have the call yet, or is too old for the way there.
    TooOld,
    /// It lets this computer do less than the call needs, or nothing any more.
    NotAllowed,
    /// The call wasn't understood.
    BadParams,
    /// No answer in the time the call has. It may still be at it.
    Late,
    /// It didn't get the call, or its answer got lost.
    Lost,
    /// Anything it said itself.
    Other,
}

impl CallFailure {
    pub fn of(error: &str) -> Self {
        let has = |text: &str| error.contains(text);
        if has("unknown method")
            // An older host's policy rules an unknown method local-only.
            || has("is not available to paired devices")
            || has("update Halterio there")
        {
            Self::TooOld
        } else if has(" needs the ") && has(" scope") || has("no longer accepts this computer") {
            Self::NotAllowed
        } else if error.starts_with("bad params: ") {
            Self::BadParams
        } else if has("no reply from device ") && has(" within ") {
            Self::Late
        } else if error.starts_with("transport: ")
            || error == "connection closed"
            || has("remote routing unavailable")
        {
            Self::Lost
        } else {
            Self::Other
        }
    }

    /// The computer refused the call before it did anything.
    pub fn before_the_work(self) -> bool {
        matches!(self, Self::TooOld | Self::NotAllowed | Self::BadParams)
    }

    /// The same call may still work later.
    pub fn may_pass(self) -> bool {
        matches!(self, Self::Late | Self::Lost)
    }
}

fn offline(name: &str) -> String {
    format!(
        "Couldn’t continue this session because {} is offline.",
        computer(name)
    )
}

/// The new session stands, but the original has no link to it (§8).
pub fn not_linked(target: &str) -> String {
    format!(
        "The session continues on {}, but the original couldn’t be marked.",
        computer(target)
    )
}

/// The title of the session that continues `title`: “(continued)” once.
pub fn continued_title(title: &str) -> String {
    const MARK: &str = "(continued)";
    let title = title.trim();
    if title.ends_with(MARK) {
        title.to_owned()
    } else {
        format!("{title} {MARK}").trim_start().to_owned()
    }
}

/// Where `chat`'s work went on, for its line: what it says itself, and only
/// when nothing was ever written there, the newest session in `known` that
/// continues it. `None` once the person dismissed it.
pub fn went_on<'a>(
    chat: &Chat,
    known: impl IntoIterator<Item = &'a Chat>,
    device_name: impl Fn(&str) -> Option<String>,
) -> Option<ChatLink> {
    if let Some(link) = &chat.continued_to {
        return link.dismissed_at.is_none().then(|| link.clone());
    }
    known
        .into_iter()
        .filter_map(|other| Some((other, other.continued_from.as_ref()?)))
        .filter(|(other, from)| from.chat_id == chat.id && other.id != chat.id)
        .max_by_key(|(other, from)| (from.at, other.created_at))
        .map(|(other, from)| ChatLink {
            chat_id: other.id.clone(),
            device_id: other.device_id.clone(),
            device_name: device_name(&other.device_id).unwrap_or_default(),
            title: other.title.clone().unwrap_or_default(),
            at: from.at,
            dismissed_at: None,
        })
}

impl ChatLink {
    /// The link to write when the person dismisses it. It is written even
    /// when it was only derived, so [`went_on`] can't bring the line back.
    pub fn dismissed(mut self, at: DateTime<Utc>) -> Self {
        self.dismissed_at = Some(at);
        self
    }
}

#[cfg(test)]
#[path = "chat_continuation_tests.rs"]
mod tests;
