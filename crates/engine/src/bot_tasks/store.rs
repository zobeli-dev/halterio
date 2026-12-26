//! What a computer keeps of its bot tasks, across restarts.
//!
//! - `{data_dir}/bot-task-settings.json`: the computer's Tasks settings.
//! - `{store_root}/bot-tasks/state.json` (owner-only): each task taken (for
//!   dedupe by `taskId`, and its reply address and token until it ends), and
//!   each conversation's session (`conversation → chatId`), so a follow-up
//!   reaches the same session. A task waiting for a project or a confirmation
//!   keeps its text until it starts; then only the record stays.
//!
//! Finished tasks are dropped after [`KEEP_DAYS`], with their tokens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration as Days, Utc};
use halterio_proto::bot_tasks::{BotTask, BotTaskSettings, TaskReply};
use serde::{Deserialize, Serialize};

use crate::EngineError;

pub(crate) const SETTINGS_FILE: &str = "bot-task-settings.json";
const STATE_DIR: &str = "bot-tasks";
const STATE_FILE: &str = "state.json";
/// How long an ended task (and a quiet conversation) is remembered.
pub(crate) const KEEP_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    /// Taken, not handled yet (an engine that stopped here handles it at
    /// its next start).
    Received,
    /// Asked which project; the conversation holds the task.
    Asking,
    /// Waiting for the person's approval (Confirm first).
    Confirming,
    /// Its message is in the session; the session's turn reports to it.
    Running,
    /// The agent is done; its branch is being pushed (`publish`).
    Publishing,
    /// The other agent reviews the pull request in `review_chat`.
    Reviewing,
    /// Its final event is out (or was given up).
    Ended,
}

/// One task this computer took.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskRecord {
    pub task_id: String,
    pub conversation: String,
    pub received_at: DateTime<Utc>,
    pub reply: TaskReply,
    /// The last `seq` sent.
    #[serde(default)]
    pub seq: u64,
    pub phase: Phase,
    /// The task itself, until it is handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<BotTask>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    /// Turns that end before this task's own does (a follow-up queued
    /// behind a running turn).
    #[serde(default)]
    pub turns_to_wait: u32,
    /// The session's last completed turn when this task's message went
    /// in: the next one is this task's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_turn: Option<String>,
    /// A turn outcome at or before this isn't this task's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_progress_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_progress: Option<String>,
    /// Agent questions and secret requests already relayed.
    #[serde(default)]
    pub asked: Vec<String>,
    /// The agent's last words on the task, for the final event: a fix
    /// round's reply is about the review, not the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
    /// The session the other agent reviews in, and since when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_since: Option<DateTime<Utc>>,
    /// Times the review went back to the author.
    #[serde(default)]
    pub fix_rounds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
}

/// A task that hasn't started its session yet: waiting for the person to
/// name the project, or to confirm.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pending {
    /// The task whose request and context the session starts with.
    pub task: BotTask,
    /// The projects the question listed, in its order.
    #[serde(default)]
    pub choices: Vec<String>,
    /// Picked, while confirming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The confirmation card's request id, and the chat it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_request: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Conversation {
    /// The task whose reply address gets the conversation's events now.
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// The commit the session's branch started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// What its pull request says it fixes ("Fixes DAN-1").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    #[serde(default)]
    pub tasks: BTreeMap<String, TaskRecord>,
    #[serde(default)]
    pub conversations: BTreeMap<String, Conversation>,
}

impl State {
    /// Drop what is older than [`KEEP_DAYS`]: ended tasks, and quiet
    /// conversations no live task belongs to.
    pub fn prune(&mut self, now: DateTime<Utc>) {
        let cutoff = now - Days::days(KEEP_DAYS);
        self.tasks
            .retain(|_, t| t.phase != Phase::Ended || t.ended_at.unwrap_or(t.received_at) > cutoff);
        let tasks = &self.tasks;
        self.conversations.retain(|_, c| {
            c.updated_at > cutoff
                || tasks
                    .get(&c.task_id)
                    .is_some_and(|t| t.phase != Phase::Ended)
        });
    }
}

pub(crate) struct Store {
    data_dir: PathBuf,
    dir: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path, store_root: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            dir: store_root.join(STATE_DIR),
        }
    }

    pub fn load_settings(&self, cloud_computer: bool) -> BotTaskSettings {
        std::fs::read(self.data_dir.join(SETTINGS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| BotTaskSettings::defaults(cloud_computer))
    }

    pub fn save_settings(&self, settings: &BotTaskSettings) -> Result<(), EngineError> {
        let bytes = serde_json::to_vec_pretty(settings)
            .map_err(|e| EngineError::Other(format!("serialize Tasks settings: {e}")))?;
        halterio_rpc::private_fs::write_private_atomic(&self.data_dir.join(SETTINGS_FILE), &bytes)
            .map_err(|e| EngineError::Other(format!("Couldn’t save the Tasks settings: {e}")))
    }

    pub fn load_state(&self) -> State {
        halterio_rpc::private_fs::read_private(&self.dir.join(STATE_FILE))
            .ok()
            .and_then(|bytes| match serde_json::from_slice(&bytes) {
                Ok(state) => Some(state),
                Err(error) => {
                    tracing::warn!(%error, "bot tasks: unreadable state; starting empty");
                    None
                }
            })
            .unwrap_or_default()
    }

    pub fn save_state(&self, state: &State) -> Result<(), EngineError> {
        halterio_rpc::private_fs::create_private_dir_all(&self.dir)
            .map_err(|e| EngineError::Other(format!("bot tasks folder: {e}")))?;
        let bytes = serde_json::to_vec(state)
            .map_err(|e| EngineError::Other(format!("serialize bot tasks: {e}")))?;
        halterio_rpc::private_fs::write_private_atomic(&self.dir.join(STATE_FILE), &bytes)
            .map_err(|e| EngineError::Other(format!("save bot tasks: {e}")))
    }
}
