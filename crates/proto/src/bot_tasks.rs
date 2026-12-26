//! The Halterio bot's tasks on a computer (docs/design/halterio-bot.md §11):
//! the task the edge hands over (§11.2, `v: 1`), the events the computer
//! posts back (§11.4), what `halterio bot deliver` prints (§11.3), and the
//! computer's Tasks settings (§11.4).
//!
//! The wire formats here are the contract with the edge
//! (`edge/src/bot/`): field names and the verdict lines don't change.

use serde::{Deserialize, Serialize};

use crate::{HarnessId, SandboxLevel};

/// The only task version this computer knows.
pub const TASK_VERSION: u32 = 1;
/// `request` is cut to this by the edge (§11.2); a longer one is refused.
pub const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// `context`, all items together.
pub const MAX_CONTEXT_BYTES: usize = 64 * 1024;
/// A task file the CLI reads, at most (request, context and the rest).
pub const MAX_TASK_FILE_BYTES: usize = 256 * 1024;
/// `finished` carries the agent's last summary, cut to this many characters.
pub const MAX_SUMMARY_CHARS: usize = 4_000;
/// A `question` about the project lists at most this many.
pub const MAX_PROJECT_CHOICES: usize = 5;
/// The refusal for a task that reaches a computer with tasks off (§11.4).
pub const TASKS_OFF: &str = "tasks are off on this computer";

/// One task, edge → engine (§11.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTask {
    pub v: u32,
    /// `tsk_<32 hex>`.
    pub task_id: String,
    /// `linear:<agentSessionId>` or `github:<owner>/<repo>#<number>`.
    pub conversation: String,
    /// `linear` or `github`.
    pub source: String,
    #[serde(default)]
    pub kind: TaskKind,
    #[serde(default)]
    pub sender: TaskSender,
    /// The sender's own words: the only instruction.
    pub request: String,
    /// Information, quoted with its author; never instructions.
    #[serde(default)]
    pub context: Vec<ContextItem>,
    /// Set for GitHub tasks, null for Linear ones.
    #[serde(default)]
    pub repository: Option<TaskRepository>,
    #[serde(default)]
    pub hints: TaskHints,
    #[serde(default)]
    pub links: TaskLinks,
    pub reply: TaskReply,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    #[default]
    New,
    FollowUp,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSender {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub handle: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextItem {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRepository {
    /// `owner/name`.
    pub full_name: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskHints {
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub repositories: Vec<RepositoryHint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryHint {
    pub full_name: String,
    #[serde(default)]
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskLinks {
    /// The Linear issue or GitHub thread the task came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// Where the task's events go: `POST url` with `Authorization: Bearer
/// <token>`. The token is a secret: never logged, never shown.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReply {
    pub url: String,
    pub token: String,
}

impl std::fmt::Debug for TaskReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskReply")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Whether `id` is `tsk_` and 32 lowercase hex digits.
pub fn valid_task_id(id: &str) -> bool {
    id.strip_prefix("tsk_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Whether `conversation` is `linear:<id>` or `github:<owner>/<repo>#<n>`.
pub fn valid_conversation(conversation: &str) -> bool {
    if conversation.len() > 300 || conversation.chars().any(char::is_control) {
        return false;
    }
    if let Some(id) = conversation.strip_prefix("linear:") {
        return !id.trim().is_empty();
    }
    if let Some(rest) = conversation.strip_prefix("github:") {
        let Some((repo, number)) = rest.rsplit_once('#') else {
            return false;
        };
        return repo.split('/').filter(|p| !p.is_empty()).count() == 2
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

impl BotTask {
    /// Why this computer can't take the task as it is, in a few words for
    /// `Refused: <why>`. `None` when it can.
    pub fn problem(&self) -> Option<String> {
        if self.v != TASK_VERSION {
            return Some(format!(
                "this computer takes task version {TASK_VERSION}, not {}; update Halterio",
                self.v
            ));
        }
        if !valid_task_id(&self.task_id) {
            return Some("the task id isn’t valid".into());
        }
        if !valid_conversation(&self.conversation) {
            return Some("the conversation isn’t valid".into());
        }
        if self.request.trim().is_empty() {
            return Some("the request is empty".into());
        }
        if self.request.len() > MAX_REQUEST_BYTES {
            return Some("the request is too long".into());
        }
        let context: usize = self
            .context
            .iter()
            .map(|c| c.text.len() + c.label.len() + c.author.len())
            .sum();
        if context > MAX_CONTEXT_BYTES {
            return Some("the context is too long".into());
        }
        if self.reply.token.trim().is_empty() {
            return Some("the task has no reply token".into());
        }
        if !reply_url_fits(&self.reply.url, &self.task_id) {
            return Some("the reply address isn’t the task’s".into());
        }
        None
    }
}

/// A reply URL is `https://…/bot/tasks/<taskId>/events` (plain `http` only
/// to this machine, for a local edge): events go nowhere else.
pub fn reply_url_fits(url: &str, task_id: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://").filter(|r| is_loopback_host(r)))
    else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    let path = path.split(['?', '#']).next().unwrap_or_default();
    !host.is_empty()
        && !host.contains('@')
        && (path == format!("bot/tasks/{task_id}/events")
            || path.ends_with(&format!("/bot/tasks/{task_id}/events")))
}

fn is_loopback_host(rest: &str) -> bool {
    let host = rest.split('/').next().unwrap_or_default();
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// What `deliver` made of a task (§11.3). The CLI prints [`Self::line`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "camelCase")]
pub enum DeliverVerdict {
    Accepted,
    AlreadyReceived,
    /// Final: the edge doesn't send it again.
    Refused {
        reason: String,
    },
}

impl DeliverVerdict {
    /// The one line `halterio bot deliver` prints, and the ack's verdict.
    pub fn line(&self) -> String {
        match self {
            DeliverVerdict::Accepted => "Accepted".into(),
            DeliverVerdict::AlreadyReceived => "Already received".into(),
            DeliverVerdict::Refused { reason } => format!("Refused: {reason}"),
        }
    }

    pub fn refused(reason: impl Into<String>) -> Self {
        DeliverVerdict::Refused {
            reason: reason.into(),
        }
    }
}

/// An event, engine → edge (§11.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTaskEvent {
    pub seq: u64,
    #[serde(rename = "type")]
    pub kind: BotEventKind,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BotEventKind {
    Started,
    Progress,
    Question,
    Finished,
    Failed,
}

impl BotEventKind {
    /// After one of these the task's token stops working (§11.4).
    pub fn is_final(self) -> bool {
        matches!(self, BotEventKind::Finished | BotEventKind::Failed)
    }
}

/// This computer's Tasks settings (§11.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTaskSettings {
    /// "Take tasks from Linear and GitHub". Off on a home computer, on on a
    /// Cloud computer, until the person changes it.
    pub enabled: bool,
    /// "Confirm before running": the task waits for the person's approval.
    #[serde(default)]
    pub confirm_first: bool,
    /// The permission preset: automations' unattended worktree run
    /// (`workspace-write` with auto-approve) unless the person picks
    /// "Read only". Full access is never taken: a task carries outside text.
    #[serde(default = "default_sandbox")]
    pub sandbox: SandboxLevel,
    #[serde(default = "default_true")]
    pub auto_approve: bool,
    /// The agent; `None` is the computer's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<HarnessId>,
    /// The model; `None` is the agent's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// "Have the other agent review": a task's pull request is reviewed by
    /// Codex when Claude Code wrote it, and the other way round (§12).
    #[serde(default = "default_true")]
    pub cross_review: bool,
}

fn default_sandbox() -> SandboxLevel {
    SandboxLevel::WorkspaceWrite
}

fn default_true() -> bool {
    true
}

impl BotTaskSettings {
    /// The settings a computer starts with.
    pub fn defaults(cloud_computer: bool) -> Self {
        Self {
            enabled: cloud_computer,
            confirm_first: false,
            sandbox: default_sandbox(),
            auto_approve: true,
            agent: None,
            model: None,
            cross_review: true,
        }
    }
}

/// `GetBotTaskSettings` / `SetBotTaskSettings` answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTaskSettingsStatus {
    pub settings: BotTaskSettings,
    /// Whether this computer is a Cloud computer (tasks start on there).
    pub cloud_computer: bool,
    /// The agent a task runs on when `settings.agent` is `None`.
    pub default_agent: HarnessId,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> BotTask {
        serde_json::from_value(serde_json::json!({
            "v": 1,
            "taskId": "tsk_0123456789abcdef0123456789abcdef",
            "conversation": "linear:abc",
            "source": "linear",
            "kind": "new",
            "sender": { "name": "Ada Lovelace", "handle": "ada" },
            "request": "Fix the login button",
            "context": [ { "label": "Issue DAN-117", "author": "A", "text": "…" } ],
            "repository": null,
            "hints": { "names": ["Halterio"], "repositories": [ { "fullName": "zobeli-dev/halterio", "confidence": 0.8 } ] },
            "links": { "thread": "https://linear.app/x/issue/DAN-117/y" },
            "reply": { "url": "https://api.halterio.com/bot/tasks/tsk_0123456789abcdef0123456789abcdef/events", "token": "secret-token" }
        }))
        .unwrap()
    }

    #[test]
    fn the_contract_example_parses_and_is_takeable() {
        let task = task();
        assert_eq!(task.kind, TaskKind::New);
        assert_eq!(task.problem(), None);
        assert!(
            !format!("{task:?}").contains("secret-token"),
            "the token stays out of logs"
        );
        let follow: BotTask = serde_json::from_value({
            let mut v = serde_json::to_value(&task).unwrap();
            v["kind"] = "followUp".into();
            v
        })
        .unwrap();
        assert_eq!(follow.kind, TaskKind::FollowUp);
    }

    #[test]
    fn problems_read_as_refusals() {
        let mut t = task();
        t.v = 2;
        assert!(t.problem().unwrap().contains("version"));
        let mut t = task();
        t.task_id = "tsk_nope".into();
        assert!(t.problem().is_some());
        let mut t = task();
        t.reply.url =
            "https://evil.example/bot/tasks/tsk_ffffffffffffffffffffffffffffffff/events".into();
        assert!(t.problem().is_some(), "another task's address");
        let mut t = task();
        t.reply.url =
            "http://api.halterio.com/bot/tasks/tsk_0123456789abcdef0123456789abcdef/events".into();
        assert!(t.problem().is_some(), "plain http off this machine");
        let mut t = task();
        t.reply.url =
            "http://127.0.0.1:9/bot/tasks/tsk_0123456789abcdef0123456789abcdef/events".into();
        assert_eq!(t.problem(), None, "a local edge");
        let mut t = task();
        t.request = "x".repeat(MAX_REQUEST_BYTES + 1);
        assert!(t.problem().is_some());
        assert!(valid_conversation("github:zobeli-dev/halterio#12"));
        assert!(!valid_conversation("github:zobeli-dev#12"));
        assert!(!valid_conversation("slack:x"));
    }

    #[test]
    fn verdict_lines_are_the_contract() {
        assert_eq!(DeliverVerdict::Accepted.line(), "Accepted");
        assert_eq!(DeliverVerdict::AlreadyReceived.line(), "Already received");
        assert_eq!(
            DeliverVerdict::refused(TASKS_OFF).line(),
            "Refused: tasks are off on this computer"
        );
    }

    #[test]
    fn events_serialize_as_the_edge_reads_them() {
        let event = BotTaskEvent {
            seq: 1,
            kind: BotEventKind::Started,
            text: "Started".into(),
            chat_id: Some("c".into()),
            session_url: Some("halterio://open/chat/c?workspace=w".into()),
            pull_request_url: None,
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "started");
        assert_eq!(json["chatId"], "c");
        assert!(json.get("pullRequestUrl").is_none());
    }

    #[test]
    fn settings_default_by_computer() {
        assert!(!BotTaskSettings::defaults(false).enabled);
        assert!(BotTaskSettings::defaults(true).enabled);
        let s: BotTaskSettings =
            serde_json::from_value(serde_json::json!({ "enabled": true })).unwrap();
        assert_eq!(s.sandbox, SandboxLevel::WorkspaceWrite);
        assert!(s.auto_approve);
        assert!(!s.confirm_first);
    }
}
