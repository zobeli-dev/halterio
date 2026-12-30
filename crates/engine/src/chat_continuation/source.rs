//! The session's own computer (§5.1, §7): is it idle and does nothing start
//! it by itself, is its checkout clean and on origin, and what goes along.
//! Nothing here changes the session, its checkout or its refs.

use std::path::Path;

use chrono::Utc;
use halterio_doc::{MessageRole, SessionMessageEntry};
use halterio_proto::chat_continuation::{
    ContinuationPlan, ContinuationRefusal, PrepareChatContinuationRequest, PushBy,
};
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{Chat, SandboxLevel, SessionStatus};
use serde::{Deserialize, Serialize};

use super::checkout::{self, Around, top_of};
use super::history::{self, History};
use crate::agent_dialogs::AgentDialogs;
use crate::automations::Automations;
use crate::bot_tasks::BotTasks;
use crate::parent_wake::ParentWake;
use crate::{DocHost, EngineError, HarnessRegistry, Repos, SessionsEngine, WorkspaceHost};

/// What the source answers when nothing is in the way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub plan: ContinuationPlan,
    /// With `history` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<SessionMessageEntry>>,
    /// Earlier messages that `entries` leaves out for their size.
    #[serde(default)]
    pub omitted: u32,
}

/// A refusal is an answer; an [`EngineError`] is not.
enum Stop {
    Refused(ContinuationRefusal),
    Failed(EngineError),
}

impl From<ContinuationRefusal> for Stop {
    fn from(refusal: ContinuationRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<EngineError> for Stop {
    fn from(error: EngineError) -> Self {
        Self::Failed(error)
    }
}

impl From<halterio_doc::DocError> for Stop {
    fn from(error: halterio_doc::DocError) -> Self {
        Self::Failed(error.into())
    }
}

/// What the engine needs to say whether a session can go on elsewhere.
pub struct ContinuationSource<'a> {
    pub workspace: &'a WorkspaceHost,
    pub doc_host: &'a DocHost,
    pub sessions: &'a SessionsEngine,
    pub registry: &'a HarnessRegistry,
    pub repos: &'a Repos,
    pub automations: &'a Automations,
    pub agent_dialogs: &'a AgentDialogs,
    pub parent_wake: &'a ParentWake,
    pub bot_tasks: &'a BotTasks,
}

impl ContinuationSource<'_> {
    /// `PrepareChatContinuation`: every check on this computer, and with
    /// `history` the conversation, read between two looks that agree.
    pub async fn prepare(
        &self,
        request: &PrepareChatContinuationRequest,
    ) -> Result<Result<Prepared, ContinuationRefusal>, EngineError> {
        match self.look(request).await {
            Ok(prepared) => Ok(Ok(prepared)),
            Err(Stop::Refused(refusal)) => {
                tracing::info!(chat = %request.chat_id, code = ?refusal.code, "session can’t continue elsewhere");
                Ok(Err(refusal))
            }
            Err(Stop::Failed(error)) => Err(error),
        }
    }

    async fn look(&self, request: &PrepareChatContinuationRequest) -> Result<Prepared, Stop> {
        let chat = self
            .workspace
            .chat(&request.chat_id)?
            .ok_or_else(|| EngineError::Other("That session no longer exists".into()))?;
        if chat.device_id != self.doc_host.device_id() {
            return Err(
                EngineError::Other("A session is checked on its own computer".into()).into(),
            );
        }
        self.idle(&chat)?;
        let doc = self.doc_host.open(&chat.id)?;
        let entries = doc.doc().read_entries()?;
        if !entries.iter().any(|entry| entry.role == MessageRole::User) {
            return Err(ContinuationRefusal::nothing_yet().into());
        }

        // A session with no folder of its own yet has no commit either.
        let folder = chat.cwd.as_deref().filter(|cwd| !cwd.is_empty());
        let cwd = crate::repos::chat_cwd_path(
            folder.ok_or_else(ContinuationRefusal::folder_gone)?,
            &self.repos.scratch_root(),
        )
        .map_err(EngineError::Other)?;
        // A Cloud computer's GitHub access for this repository, renewed.
        if cwd.is_dir()
            && let Some(Err(reason)) = self.registry.github_access_for_checkout(&cwd).await
        {
            tracing::debug!(%reason, "checking origin without fresh GitHub access");
        }
        let device_name = self.device_name()?;
        let held_at = self.sessions.enforcement().level_of(&chat.id);
        let sharing = self.sharing(&chat.id, &cwd)?;
        let around = Around {
            source_name: &device_name,
            at_work: self.at_work(&sharing)?,
            push: push_by(&chat, held_at, !sharing.is_empty()),
        };
        let found = checkout::check(&cwd, request.expected_commit.as_deref(), &around).await?;

        let history = if request.history {
            // The session may have started while origin answered: the same
            // questions again, then the conversation has to be as it was.
            self.idle(&chat)?;
            checkout::unchanged(&cwd, &found, &around).await?;
            self.idle(&chat)?;
            if doc.doc().read_entries()? != entries {
                return Err(ContinuationRefusal::working().into());
            }
            Some(history::bounded(
                entries.into_iter().filter_map(history::portable).collect(),
            ))
        } else {
            None
        };
        let plan = ContinuationPlan {
            chat_id: chat.id.clone(),
            device_id: chat.device_id.clone(),
            device_name,
            title: crate::chat_fork::title_of(&chat),
            // The account names a sign-in on this computer.
            config: chat
                .config
                .clone()
                .map(|config| halterio_proto::ChatConfig {
                    account: None,
                    ..config
                }),
            held_at,
            cwd: cwd.to_string_lossy().into_owned(),
            github_repo: crate::source_control::github_repository(&found.origin).await,
            origin_url: crate::project_copy::without_credentials(&found.origin),
            root: found.root,
            subfolder: found.subfolder,
            branch: found.branch,
            commit: found.commit,
            pull_request: self.open_pull_request(&chat.id),
            submodules: found.submodules,
            hidden_edits: found.hidden_edits,
        };
        let (entries, omitted) = match history {
            Some(History { entries, omitted }) => (Some(entries), omitted),
            None => (None, 0),
        };
        Ok(Prepared {
            plan,
            entries,
            omitted,
        })
    }

    /// Checks 4 to 13.
    fn idle(&self, chat: &Chat) -> Result<(), Stop> {
        // A bug can be top level, and answers to nobody but the person.
        if !chat.is_top_level()
            || self
                .workspace
                .hive_bugs()
                .iter()
                .any(|bug| bug.session_id == chat.id)
        {
            return Err(ContinuationRefusal::not_its_own_session().into());
        }
        match self.own_starters(&chat.id)? {
            Some(refusal) => Err(refusal.into()),
            None => Ok(()),
        }
    }

    /// What `chat` is doing, or would start by itself: two computers must
    /// not go on with the same work. This is the one list of those
    /// (`crate::boot_hold` names them too). Whoever adds a way for a session
    /// to start without the person adds it here.
    ///
    /// They are read in the order work moves through them, from what decides
    /// to send, over the queue and the ledger, to the turn: one that moves on
    /// while this reads is met further down, never missed. They are reported
    /// in the design's order.
    fn own_starters(&self, chat_id: &str) -> Result<Option<ContinuationRefusal>, EngineError> {
        let side_chat = self
            .side_chat_at_work(chat_id)?
            .then(ContinuationRefusal::side_chat_working);
        let dialog = self
            .agent_dialogs
            .watch()
            .borrow()
            .get(chat_id)
            .is_some_and(|dialogs| !dialogs.open.is_empty());
        let messaging = self.automations.messaging(chat_id)?;
        let watcher = messaging
            .iter()
            .find_map(|automation| automation.watcher.as_ref())
            .map(|watcher| ContinuationRefusal::watching(&watcher.on));
        let automation = messaging
            .iter()
            .find(|automation| automation.watcher.is_none())
            .map(|automation| ContinuationRefusal::automation_messages(&automation.name));
        let goal = self
            .workspace
            .goal(chat_id)
            .is_some_and(|goal| goal.is_active())
            .then(ContinuationRefusal::active_goal);
        let retry = (self
            .sessions
            .limit_book()
            .is_some_and(|book| book.pending(chat_id))
            || self
                .sessions
                .retry_book()
                .is_some_and(|book| book.holds_queue(chat_id)))
        .then(ContinuationRefusal::about_to_retry);
        let checks = self.fixing_checks(chat_id);
        let bot_task = self.bot_tasks.at_work_in(chat_id);
        let doc = self.doc_host.open(chat_id)?;
        let queued =
            (!doc.doc().read_queue()?.is_empty()).then(ContinuationRefusal::queued_message);
        let on_its_way = crate::goals::turn_on_its_way(&doc.doc().read_commands()?);
        let awaiting = self
            .sessions
            .session_status(chat_id)
            .is_some_and(|session| session.status == SessionStatus::AwaitingInput);
        let working = on_its_way || bot_task || self.at_work_here(chat_id);
        Ok((dialog || awaiting)
            .then(ContinuationRefusal::waiting_for_answer)
            .or(working.then(ContinuationRefusal::working))
            .or(queued)
            .or(watcher)
            .or(goal)
            .or(retry)
            .or(checks)
            .or(side_chat)
            .or(automation))
    }

    /// A turn, work left running after one, or a voice call.
    fn at_work_here(&self, chat_id: &str) -> bool {
        self.sessions.turn_in_flight(chat_id)
            || self.sessions.holds_background_work(chat_id)
            || self.sessions.voice_live(chat_id)
    }

    /// “Fix failing checks” is on for an open pull request of `chat_id`.
    fn fixing_checks(&self, chat_id: &str) -> Option<ContinuationRefusal> {
        let preferences = self.workspace.sidebar_preferences_snapshot();
        preferences
            .pull_requests
            .iter()
            .filter(|link| link.session_id == chat_id && link.is_visible() && link.is_open())
            .find(|link| preferences.auto_fix_ci.is_on(link))
            .map(|link| ContinuationRefusal::fixing_checks(link.number().unwrap_or_default()))
    }

    /// A side chat works, or one below it (it reports up the same way), or a
    /// report is about to be sent.
    fn side_chat_at_work(&self, chat_id: &str) -> Result<bool, EngineError> {
        let chats = self.workspace.read_chats()?;
        let mut below: Vec<&Chat> = Vec::new();
        let mut parents = vec![chat_id];
        while let Some(parent) = parents.pop() {
            for chat in &chats {
                if chat.parent_chat_id.as_deref() == Some(parent)
                    && chat.id != chat_id
                    && !below.iter().any(|seen| seen.id == chat.id)
                {
                    below.push(chat);
                    parents.push(&chat.id);
                }
            }
        }
        if below.is_empty() {
            return Ok(false);
        }
        let now = Utc::now();
        let sessions = self.workspace.read_sessions()?;
        for chat in &below {
            let at_work = if chat.device_id == self.doc_host.device_id() {
                self.at_work_here(&chat.id) || !chat.archived && self.on_its_way(&chat.id)?
            } else {
                let session = sessions.iter().find(|session| session.chat_id == chat.id);
                matches!(
                    effective_indicator(session, now),
                    Indicator::Working | Indicator::AwaitingInput
                )
            };
            if at_work {
                return Ok(true);
            }
        }
        Ok(self.parent_wake.owes(chat_id))
    }

    fn on_its_way(&self, chat_id: &str) -> Result<bool, EngineError> {
        let doc = self.doc_host.open(chat_id)?;
        Ok(crate::goals::turn_on_its_way(&doc.doc().read_commands()?))
    }

    /// The other sessions of this computer in the checkout `cwd` is in.
    fn sharing(&self, chat_id: &str, cwd: &Path) -> Result<Vec<Chat>, EngineError> {
        let Some(top) = top_of(cwd) else {
            return Ok(Vec::new());
        };
        let scratch = self.repos.scratch_root();
        Ok(self
            .workspace
            .read_chats()?
            .into_iter()
            .filter(|chat| {
                chat.id != chat_id && !chat.archived && chat.device_id == self.doc_host.device_id()
            })
            .filter(|chat| {
                chat.cwd
                    .as_deref()
                    .filter(|cwd| !cwd.is_empty())
                    .and_then(|cwd| crate::repos::chat_cwd_path(cwd, &scratch).ok())
                    .and_then(|cwd| top_of(&cwd))
                    .is_some_and(|other| other == top)
            })
            .collect())
    }

    /// The title of one of `sharing` that is at work.
    fn at_work(&self, sharing: &[Chat]) -> Result<Option<String>, EngineError> {
        for chat in sharing {
            if self.on_its_way(&chat.id)? || self.at_work_here(&chat.id) {
                return Ok(Some(crate::chat_fork::title_of(chat)));
            }
        }
        Ok(None)
    }

    fn open_pull_request(&self, chat_id: &str) -> Option<u64> {
        self.workspace
            .session_pull_requests()
            .iter()
            .find(|link| link.session_id == chat_id && link.is_visible() && link.is_open())
            .and_then(|link| link.number())
    }

    fn device_name(&self) -> Result<String, EngineError> {
        Ok(self
            .workspace
            .read_devices()?
            .into_iter()
            .find(|device| device.id == self.doc_host.device_id())
            .map(|device| device.name)
            .unwrap_or_default())
    }
}

/// Who can commit and push what is missing.
fn push_by(chat: &Chat, held_at: Option<SandboxLevel>, shared: bool) -> PushBy {
    let read_only = chat
        .config
        .as_ref()
        .is_some_and(|config| config.sandbox == SandboxLevel::ReadOnly);
    if read_only || held_at.is_some() {
        PushBy::Person
    } else if shared {
        PushBy::AgentInSharedFolder
    } else {
        PushBy::Agent
    }
}

#[cfg(test)]
#[path = "source_tests.rs"]
mod tests;
