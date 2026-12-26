//! Agent orchestration (Phase 7, `docs/design/agent-orchestration.md`).
//!
//! - O1: `create_chat { worktree }` runs a child in a fresh `halterio/<name>`
//!   worktree. The host makes it when the first Run arrives
//!   (`doc_host.rs` `materialize_worktree`), as the composer's New worktree
//!   does, so this module only checks the request and builds the spec.
//! - O2: `wait_for_chats { until: any | all }` waits on several chats at
//!   once, built on the same per-chat wait as `wait_for_turn`.
//! - O5: a side chat's `report_result` hands its parent a structured result
//!   (`ReportSideChatResult`, stored as a `result` part in the child's doc).
//!   The name is shared with an automation run's `report_result`: a chat sees
//!   one of the two, never both (`crate::automations` keeps its own).
//!
//! Every wait on a turn this connection sent also watches the send's
//! command (`GetCommandStatus`, [`Tools::settle_turn`]): a Run the host
//! rejects before a turn starts, such as a worktree it can't make, settles
//! the wait as `rejected` with the host's reason instead of running out the
//! timeout.
//!
//! A child module of `tools` so it can reuse the connection's pending turns
//! without widening anything in the inherited file.

use std::collections::HashSet;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use halterio_doc::SessionCommandStatus;
use halterio_proto::{Chat, Session, Space, WorktreeSpec};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{MAX_BATCH, ToolDef, Tools, TurnStart, wait_duration};
use crate::halterio::{TurnOutcome, session_for};

/// A settled turn wait: why it ended, the session row, and for a rejected
/// send the host's reason.
type Settled = (TurnOutcome, Option<Session>, Option<String>);

/// How often a wait reads the state of the command it waits on.
const COMMAND_POLL: Duration = Duration::from_millis(300);
/// Reads that fail in a row before a wait stops watching its command (an
/// engine from before `GetCommandStatus`) and waits on the session alone.
const COMMAND_POLL_ERRORS: u32 = 3;

pub(super) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The command a `deliver` queued (`sent`), for the pending turn: a Run or
/// Steer has one; a queue-row send doesn't.
pub(super) fn sent_command(sent: &Value) -> Option<String> {
    matches!(sent["delivery"].as_str(), Some("run" | "steer"))
        .then(|| sent["id"].as_str())
        .flatten()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// Why a command that resolved as `status` won't start a turn, or `None`
/// when it ran.
fn unstarted(status: SessionCommandStatus, resolution: Option<String>) -> Option<String> {
    let fallback = match status {
        SessionCommandStatus::Pending | SessionCommandStatus::Applied => return None,
        SessionCommandStatus::Rejected => "its device rejected it without a reason",
        SessionCommandStatus::Expired => "it expired before its device ran it",
        SessionCommandStatus::Superseded => "a later command replaced it",
        SessionCommandStatus::Cancelled => "it was cancelled before it ran",
    };
    Some(
        resolution
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| fallback.to_owned()),
    )
}

pub(super) const WAIT_FOR_CHATS: &str = "wait_for_chats";
/// Same name as the automation run's tool (`crate::automations::REPORT`).
pub(super) const REPORT_RESULT: &str = crate::automations::REPORT;

/// Set by the engine on the MCP server of a chat that has a parent.
const PARENT_ENV: &str = "HALTERIO_PARENT_CHAT_ID";

/// The parent of the chat this server speaks for, as the engine stamped it.
pub(super) fn parent_from_env() -> Option<String> {
    std::env::var(PARENT_ENV)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

const REPORT_RESULT_DESCRIPTION: &str = "You are a side chat: another agent's chat started you and is waiting for your work. When you finish the task it gave you, call report_result once, then end your turn with a short reply. status: done (the task is finished), blocked (you need a decision, an answer or access you can't get; say what), failed (you couldn't do it; say why). summary (at most 2 KB) is what the parent reads first, in place of your last reply: what you did or found, and anything it must do next. artifacts point it at the work: the branch you committed to, the files you changed, a pull request URL, notes. Your parent gets the result when your turn ends, or from its wait. If you started side chats of your own, they report to you: report once your task, theirs included, is done. Report again if a later message gives you a new task.";

/// What a side chat's server puts before its instructions (O5), next to the
/// routing header on its parent's messages ([`SIDE_HEADER_TAIL`]). First,
/// not last: Claude Code cuts a stdio server's instructions at 4,096
/// characters, and the base instructions are longer, so appended it never
/// reached a Claude child (the O5 round with instructions only: 0 of 2).
pub(super) const SIDE_CHAT_INSTRUCTIONS: &str = "You are a side chat: another agent's chat (your parent) started you and gave you your task. When it is done, call `report_result` (status done, blocked or failed; a short summary; artifacts: your branch, the files you changed, a pull request) before your final reply: your parent reads that in place of your reply. Side chats you start yourself, where this device allows it, report to you; report once your whole task is done. Don't message your parent to report; `send_message` it only to ask what you can't proceed without.\n\n";

/// The routing header's tail on a parent's message to its side chat, before
/// the parent's id (`Tools::attribute`). Parsed by the transcript
/// (`crates/ui/src/transcript.rs` `agent_message_display`): keep in step.
pub(super) const SIDE_HEADER_TAIL: &str = "Before your final reply, call the Halterio `report_result` tool with your status, a summary and your branch and files: that is what your parent reads. To ask it something, use `send_message`, chat ";

/// The side chat's `report_result`, offered instead of the automation one.
pub(super) fn report_result_def() -> ToolDef {
    ToolDef {
        name: REPORT_RESULT,
        description: REPORT_RESULT_DESCRIPTION,
        input_schema: report_result_schema(),
    }
}

fn report_result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "status": { "type": "string", "enum": ["done", "blocked", "failed"] },
            "summary": { "type": "string", "maxLength": halterio_doc::RESULT_SUMMARY_MAX },
            "artifacts": {
                "type": "object",
                "properties": {
                    "branch": { "type": "string", "description": "The branch with your commits (get it with git branch --show-current)." },
                    "files": { "type": "array", "items": { "type": "string" }, "maxItems": halterio_doc::RESULT_FILES_MAX, "description": "Files you created or changed, relative to your working directory." },
                    "prUrl": { "type": "string", "description": "A pull request you opened." },
                    "notes": { "type": "string", "description": "Anything else the parent should know: caveats, follow-ups, how to verify." }
                }
            }
        },
        "required": ["status", "summary"]
    })
}

#[derive(Deserialize)]
pub(super) struct ReportResultArgs {
    status: String,
    summary: String,
    #[serde(default)]
    artifacts: Option<halterio_doc::ResultArtifacts>,
}

/// After the first chat settles in an `any` wait, how long the others get to
/// settle too. Chats that finish together come back together, so a parent
/// looping on `wait_for_chats` doesn't take one extra turn per sibling.
const ANY_GRACE: Duration = Duration::from_millis(500);

pub(super) const WORKTREE_DESCRIPTION: &str = "Run the chat in a fresh halterio/<name> git worktree of the project, so parallel children don't edit one checkout. Use it whenever chats you start may write files in the same project at the same time. true branches off the project's HEAD; {\"base\": \"<branch, tag or commit>\"} branches off that (commit your own work and pass your branch to build on it). Needs a git project and a prompt; not with cwd or branch. With cloud, the worktree is made in the Cloud computer's clone, and true branches off what GitHub has. The host creates the worktree when the first turn starts; get_chat then shows its cwd and branch.";

/// `create_chat`'s `worktree` property. Built here, not inline: every value in
/// one `json!` literal shares its frame, and the catalog's stack is already
/// tight in debug builds (an engine test overflowed on Linux).
pub(super) fn worktree_schema() -> Value {
    json!({
        "oneOf": [
            { "type": "boolean" },
            { "type": "object", "properties": { "base": { "type": "string" } } }
        ],
        "description": WORKTREE_DESCRIPTION
    })
}

pub(super) fn report_schema() -> Value {
    json!({
        "type": "boolean",
        "default": true,
        "description": "Side chats only. When its turn ends, stops on a question or fails, a side chat you sent work to reports back to you: if you are still working, after your turn; otherwise as a new message to you. A wait that already returned the result skips the report. false: never report; wait for it or read it yourself."
    })
}

pub(super) fn catalog() -> Vec<ToolDef> {
    vec![ToolDef {
        name: WAIT_FOR_CHATS,
        description: "Wait on several chats at once, typically the side chats you started with create_chats or send_messages (wait false). until 'any' (default) returns as soon as one settles, together with every other chat that settles within half a second; until 'all' returns when all have settled or the deadline passes. Settled means completed, awaitingInput (answer with respond_to_input), interrupted, errored, or rejected (its device refused the message before a turn started, for example a worktree it couldn't make; turn.reason says why), as in wait_for_turn. Each settled entry carries its turn: the replies, the side chat's result when it called report_result, and handBack for one that finished in a worktree of its own. pending lists the chats still running: pass only those to the next call, because a chat that already settled settles again at once. Wait when you need the results in this turn; with nothing else to do meanwhile, end your turn instead, and the side chats report back to you.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "chats": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MAX_BATCH,
                    "items": { "type": "string" },
                    "description": "Chat ids, unique id prefixes or exact titles."
                },
                "until": { "type": "string", "enum": ["any", "all"], "default": "any" },
                "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 3600, "default": 600 }
            },
            "required": ["chats"]
        }),
    }]
}

/// `create_chat`'s `worktree`: `true`, or an object naming the base.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(super) enum WorktreeArg {
    Flag(bool),
    Spec { base: Option<String> },
}

impl WorktreeArg {
    /// The base to branch off, or `None` when no worktree was asked for.
    fn base(&self) -> Option<String> {
        match self {
            Self::Flag(false) => None,
            Self::Flag(true) => Some("HEAD".into()),
            Self::Spec { base } => Some(
                base.as_deref()
                    .map(str::trim)
                    .filter(|b| !b.is_empty())
                    .unwrap_or("HEAD")
                    .to_owned(),
            ),
        }
    }
}

/// What `create_chat` was asked for besides the worktree, for the checks.
pub(super) struct WorktreeRequest<'a> {
    pub worktree: Option<&'a WorktreeArg>,
    pub space: Option<&'a Space>,
    pub cwd: bool,
    pub branch: bool,
    pub prompt: bool,
}

/// The spec for the child's first Run, or why the request is refused. Runs
/// before any write, like `kind` validation.
pub(super) fn worktree_spec(request: WorktreeRequest<'_>) -> anyhow::Result<Option<WorktreeSpec>> {
    let Some(base) = request.worktree.and_then(WorktreeArg::base) else {
        return Ok(None);
    };
    anyhow::ensure!(
        !request.cwd,
        "worktree and cwd can't be combined: the worktree is the chat's folder"
    );
    anyhow::ensure!(
        !request.branch,
        "worktree and branch can't be combined: the host names the halterio/<name> branch (use worktree.base to pick what it branches off)"
    );
    anyhow::ensure!(
        request.prompt,
        "worktree needs a prompt: the worktree is made when the first turn starts"
    );
    let space = request
        .space
        .ok_or_else(|| anyhow::anyhow!("worktree needs a project (see list_projects)"))?;
    anyhow::ensure!(
        space.git_detected,
        "project {} isn't a git repository, so it can't have worktrees",
        space.display_name()
    );
    // The base goes to `git worktree add` as an argument: never an option.
    anyhow::ensure!(
        !base.starts_with('-') && !base.chars().any(|c| c.is_whitespace() || c.is_control()),
        "worktree base {base:?} isn't a branch, tag or commit"
    );
    Ok(Some(WorktreeSpec {
        repo_path: space.path.clone(),
        base,
        space_id: Some(space.id.clone()),
    }))
}

#[derive(Deserialize)]
pub(super) struct WaitForChatsArgs {
    chats: Vec<String>,
    until: Option<String>,
    timeout_secs: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Until {
    Any,
    All,
}

impl Tools {
    /// `resolve_chat`, or the chat this connection just created when its row
    /// hasn't reached WatchChats yet (a wait straight after create_chats).
    pub(super) async fn resolve_waitable(&self, key: &str) -> anyhow::Result<Chat> {
        match self.halterio.resolve_chat(key).await {
            Ok(chat) => Ok(chat),
            Err(error) => self
                .pending_turns
                .lock()
                .await
                .get(key.trim())
                .and_then(|pending| pending.created.clone())
                .ok_or(error),
        }
    }

    /// `wait_for_turn`'s wait for one chat: the turn this connection started
    /// when it sent one, else whatever the chat is doing now.
    pub(super) async fn wait_turn(&self, chat: &Chat, timeout: Duration) -> anyhow::Result<Value> {
        let pending = self.pending_turns.lock().await.get(&chat.id).cloned();
        match pending {
            Some(pending) => self.await_pending_turn(chat, pending, timeout).await,
            None => {
                self.await_turn(chat, None, false, timeout, TurnStart::default(), None)
                    .await
            }
        }
    }

    /// The session wait for a turn a send started
    /// (`Halterio::wait_for_turn`), raced against the send's command. A command the host
    /// rejects, or that expires or is cancelled first, settles the wait as
    /// [`TurnOutcome::Rejected`] with its reason; once the command applies,
    /// the session decides. Boxed for the same reason as `wait_for_chats`.
    pub(super) fn settle_turn<'a>(
        &'a self,
        chat: &'a Chat,
        baseline: Option<&'a Session>,
        timeout: Duration,
        command: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<Settled>> {
        Box::pin(async move {
            let wait = self.halterio.wait_for_turn(chat, baseline, true, timeout);
            tokio::select! {
                settled = wait => {
                    let (outcome, session) = settled?;
                    Ok((outcome, session, None))
                }
                reason = self.rejection(&chat.id, command) => {
                    let session = match self.halterio.sessions().await {
                        Ok(rows) => session_for(&rows, chat),
                        Err(_) => baseline.cloned(),
                    };
                    Ok((TurnOutcome::Rejected, session, Some(reason)))
                }
            }
        })
    }

    /// Resolves with the reason once `command` is known not to start a turn;
    /// never resolves while it is pending or after it applied.
    async fn rejection(&self, chat_id: &str, command: &str) -> String {
        let mut errors = 0;
        loop {
            match self.halterio.command_resolution(chat_id, command).await {
                Ok(Some((status, resolution))) => match unstarted(status, resolution) {
                    Some(reason) => return reason,
                    None => break,
                },
                Ok(None) => errors = 0,
                Err(error) => {
                    errors += 1;
                    tracing::debug!(chat = %chat_id, %command, %error, "GetCommandStatus");
                    if errors >= COMMAND_POLL_ERRORS {
                        break;
                    }
                }
            }
            tokio::time::sleep(COMMAND_POLL).await;
        }
        std::future::pending().await
    }

    /// The worktree this connection asked for on `chat`'s first Run, while the
    /// host hasn't made it yet. A Run carries its cwd from when it was sent, so
    /// a follow-up sent before then would run in the project checkout; sent
    /// with the spec, the host reuses the chat's worktree instead. The host
    /// stamps the `halterio/<name>` branch when it makes one.
    pub(super) async fn unmade_worktree(&self, chat: &Chat) -> Option<WorktreeSpec> {
        let made = chat
            .branch
            .as_deref()
            .is_some_and(|b| b.starts_with("halterio/"));
        if made {
            return None;
        }
        lock(&self.worktrees).get(&chat.id).cloned()
    }

    /// Tell the engine (`ParentWake seen`) that a wait showed `chat`'s state
    /// to its parent, when this server speaks for that parent. Best effort:
    /// an engine from before O3 doesn't know the method. Boxed for the same
    /// reason as `wait_for_chats`.
    /// `rejected` is the send the wait saw rejected, which the engine
    /// reports as a failure otherwise.
    pub(super) fn mark_seen<'a>(
        &'a self,
        chat: &'a Chat,
        session: Option<&'a halterio_proto::Session>,
        rejected: Option<&'a str>,
    ) -> futures::future::BoxFuture<'a, ()> {
        Box::pin(async move {
            // H13: any lead of the bug whose crew `chat` is hears its
            // turns, so its wait sees them as the parent's does.
            if self.sender_to(chat).await == super::hive_leads::Sender::Other {
                return;
            }
            // The engine keys a turn by its completed outcome's time.
            let finished_at = session
                .and_then(|s| s.last_turn_outcome.as_ref())
                .filter(|o| o.status == halterio_proto::DoneStatus::Completed)
                .map(|o| o.finished_at.timestamp_millis());
            // `by`: the engine takes only the report owed to this chat.
            let by = self.halterio.origin().chat_id.as_deref();
            let mut seen = json!({ "op": "seen", "chatId": chat.id, "finishedAt": finished_at, "by": by });
            if let Some(command) = rejected {
                seen["rejected"] = json!(command);
            }
            if let Err(error) = self
                .halterio
                .call(halterio_rpc::methods::PARENT_WAKE, seen)
                .await
            {
                tracing::debug!(chat = %chat.id, %error, "ParentWake seen");
            }
        })
    }

    /// `create_chat { report: false }`.
    pub(super) fn opt_out_of_reports<'a>(
        &'a self,
        chat_id: &'a str,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.halterio
                .call(
                    halterio_rpc::methods::PARENT_WAKE,
                    json!({ "op": "report", "chatId": chat_id, "report": false }),
                )
                .await
                .map(|_| ())
                .map_err(|error| {
                    anyhow::anyhow!("the chat was created, but report: false failed: {error:#}")
                })
        })
    }

    /// O5: a side chat's result for its parent. Checked here so the agent
    /// gets the reason at once; the engine checks again and refuses chats
    /// without a parent, so a top-level chat can't fake a child's report.
    /// Boxed for the same reason as `wait_for_chats`.
    pub(super) fn report_result(
        &self,
        args: ReportResultArgs,
    ) -> futures::future::BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(async move {
            let chat = self.halterio.origin().chat_id.clone().ok_or_else(|| {
                anyhow::anyhow!("report_result only works from a side chat Halterio runs")
            })?;
            anyhow::ensure!(
                self.parent.is_some(),
                "report_result is for side chats: this chat has no parent to report to"
            );
            let report = halterio_doc::ResultReport::validate(
                &args.status,
                &args.summary,
                args.artifacts.unwrap_or_default(),
            )
            .map_err(anyhow::Error::msg)?;
            let stored = self
                .halterio
                .call(
                    halterio_rpc::methods::REPORT_SIDE_CHAT_RESULT,
                    json!({
                        "chatId": chat,
                        "status": report.status.as_str(),
                        "summary": report.summary,
                        "artifacts": report.artifacts,
                    }),
                )
                .await?;
            Ok(json!({
                "recorded": true,
                "status": report.status.as_str(),
                "parentChatId": stored.get("parentChatId").cloned().unwrap_or(json!(self.parent)),
                "note": "Your parent gets this when your turn ends. End your turn now with a short reply.",
            }))
        })
    }

    /// Boxed in a plain function so `Tools::call`'s dispatch frame holds a
    /// pointer, not this future: debug builds give every match arm its own
    /// stack slots, and an engine test already runs close to its 2 MiB stack.
    pub(super) fn wait_for_chats(
        &self,
        args: WaitForChatsArgs,
    ) -> futures::future::BoxFuture<'_, anyhow::Result<Value>> {
        Box::pin(self.wait_for_chats_inner(args))
    }

    async fn wait_for_chats_inner(&self, args: WaitForChatsArgs) -> anyhow::Result<Value> {
        anyhow::ensure!(
            (1..=MAX_BATCH).contains(&args.chats.len()),
            "chats must contain between 1 and {MAX_BATCH} items"
        );
        let until = match args.until.as_deref().map(str::trim) {
            None | Some("any") => Until::Any,
            Some("all") => Until::All,
            Some(other) => anyhow::bail!("unknown until {other:?}; expected any or all"),
        };
        let own = self.halterio.origin().chat_id.clone();
        let mut chats = Vec::new();
        let mut seen = HashSet::new();
        for key in &args.chats {
            let chat = self.resolve_waitable(key).await?;
            anyhow::ensure!(
                own.as_deref() != Some(chat.id.as_str()),
                "you can't wait for your own chat ({})",
                super::short(&chat.id)
            );
            if seen.insert(chat.id.clone()) {
                chats.push(chat);
            }
        }
        let timeout = wait_duration(args.timeout_secs);
        let mut waits: FuturesUnordered<_> = chats
            .iter()
            .map(|chat| async move { (chat, self.wait_turn(chat, timeout).await) })
            .collect();

        let mut settled = Vec::new();
        let mut grace: Option<tokio::time::Instant> = None;
        loop {
            let next = match grace {
                Some(deadline) => match tokio::time::timeout_at(deadline, waits.next()).await {
                    Ok(next) => next,
                    Err(_) => break,
                },
                None => waits.next().await,
            };
            let Some((chat, turn)) = next else { break };
            let entry = match turn {
                Ok(turn) if turn["timedOut"] == true => continue,
                Ok(turn) => json!({ "chatId": chat.id, "title": chat.title, "turn": turn }),
                // One chat's failure (a transcript read, a vanished host)
                // settles that chat, not the whole wait.
                Err(error) => json!({
                    "chatId": chat.id, "title": chat.title, "error": format!("{error:#}"),
                }),
            };
            settled.push(entry);
            if until == Until::Any && grace.is_none() {
                grace = Some(tokio::time::Instant::now() + ANY_GRACE);
            }
        }
        // Dropping `waits` cancels the rest; their pending turns stay, so a
        // later wait still waits for the turn this connection sent.
        drop(waits);

        let done: HashSet<&str> = settled
            .iter()
            .filter_map(|entry| entry["chatId"].as_str())
            .collect();
        let pending: Vec<&str> = chats
            .iter()
            .map(|chat| chat.id.as_str())
            .filter(|id| !done.contains(id))
            .collect();
        let timed_out = !pending.is_empty() && (until == Until::All || settled.is_empty());
        Ok(json!({
            "until": if until == Until::Any { "any" } else { "all" },
            "settled": settled,
            "pending": pending,
            "timedOut": timed_out,
        }))
    }
}
