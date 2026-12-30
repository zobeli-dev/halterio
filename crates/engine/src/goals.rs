//! Persistent goals (IM3, docs/design/goals.md): while a session's goal is
//! active, its host starts the next turn itself after each clean one, until
//! the agent says the goal is met (`goal_update`), a stop rule fires, or the
//! person pauses it.
//!
//! - The goal is a registry row ([`halterio_proto::goals`]) that only the
//!   session's host writes: the `Goal` RPC is forwarded there, and one lock
//!   here covers every read-modify-write, so the person's Pause and this
//!   loop's turn count never race.
//! - The loop watches the sessions and the registry, like hand-back reports
//!   (`parent_wake.rs`); `sessions.rs` has no hooks for it. Its own
//!   bookkeeping per session ([`Track`]) is a file in the profile's store.
//! - A continuation is a Run on the session's command ledger, built as a
//!   queued message's is: the chat's own config and the last run's approval
//!   setting. A goal never widens a session's permissions.
//! - [`decide`] is the whole state machine, without the engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_doc::{
    MessagePart, MessageRole, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus,
    SessionMessageEntry,
};
use halterio_proto::goals::{
    GoalAction, GoalPause, GoalReport, MAX_GOAL_CHARS, QUIET_TURNS, SessionGoal, clean_summary,
    continuation_prompt, in_plan_mode, is_continuation,
};
use halterio_proto::{Chat, DoneStatus, Session, SessionStatus};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::DocHost;
use crate::sessions::SessionsEngine;
use crate::workspace_host::WorkspaceHost;

pub const STORE_FILE: &str = "goal-turns.json";
/// Turn ends arrive on the sessions watch; this catches a command the host
/// rejected, and a clock passing a budget.
const TICK: Duration = Duration::from_secs(1);

/// Every goal row write on this engine goes through here.
static WRITES: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Goal` RPC params.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalParams {
    pub chat_id: String,
    pub action: GoalAction,
}

/// Carry out `action` on `chat_id`'s goal, on this device, which must host
/// the session. Returns the goal as it now stands. The error is a sentence
/// for the agent or the person.
pub fn act(
    workspace: &WorkspaceHost,
    chat_id: &str,
    action: GoalAction,
    now: DateTime<Utc>,
) -> Result<Option<SessionGoal>, String> {
    let _writes = lock(&WRITES);
    let chat = workspace
        .chat(chat_id)
        .ok()
        .flatten()
        .ok_or("That session no longer exists")?;
    if chat.device_id != workspace.device_id() {
        return Err("Only the computer running this session can change its goal".into());
    }
    let current = workspace.goal(chat_id);
    let put = |goal: SessionGoal| -> Result<Option<SessionGoal>, String> {
        workspace.put_goal(&goal).map_err(|e| e.to_string())?;
        Ok(Some(goal))
    };
    match action {
        GoalAction::Set {
            text,
            max_turns,
            max_minutes,
        } => {
            if chat.parent_chat_id.is_some() {
                return Err("A side chat can\u{2019}t have a goal".into());
            }
            if chat.archived {
                return Err("This session is archived".into());
            }
            let text = text.trim();
            if text.is_empty() {
                return Err("Say what the goal is".into());
            }
            if text.chars().count() > MAX_GOAL_CHARS {
                return Err(format!(
                    "A goal can be at most {MAX_GOAL_CHARS} characters long"
                ));
            }
            put(SessionGoal::new(chat_id, text, max_turns, max_minutes, now))
        }
        GoalAction::Pause => match current {
            Some(mut goal) if goal.is_active() => {
                goal.pause(GoalPause::Paused, now);
                put(goal)
            }
            other => Ok(other),
        },
        GoalAction::Resume => match current {
            Some(mut goal) if goal.status == halterio_proto::goals::GoalStatus::Paused => {
                goal.resume(now);
                put(goal)
            }
            other => Ok(other),
        },
        GoalAction::Achieve => match current {
            Some(mut goal) if goal.status != halterio_proto::goals::GoalStatus::Achieved => {
                goal.achieve(None, now);
                put(goal)
            }
            other => Ok(other),
        },
        GoalAction::Clear => {
            workspace.clear_goal(chat_id);
            Ok(None)
        }
        GoalAction::Report { status, summary } => {
            let mut goal = current
                .filter(|goal| goal.status != halterio_proto::goals::GoalStatus::Achieved)
                .ok_or("This session has no goal to update")?;
            match status {
                GoalReport::Achieved => goal.achieve(clean_summary(&summary), now),
                GoalReport::Blocked => {
                    goal.summary = clean_summary(&summary);
                    goal.pause(GoalPause::Blocked, now);
                }
            }
            put(goal)
        }
    }
}

/// A message the person scheduled went out (Send later, IM14): it is theirs,
/// so an active goal pauses as it does for any message the loop didn't send.
/// The loop can miss it: an idle session sends it at once, and it never
/// passes through the command ledger.
pub(crate) fn pause_for_user_message(workspace: &WorkspaceHost, chat_id: &str, now: DateTime<Utc>) {
    let _writes = lock(&WRITES);
    let Some(mut goal) = workspace.goal(chat_id).filter(SessionGoal::is_active) else {
        return;
    };
    goal.pause(GoalPause::UserMessage, now);
    if let Err(error) = workspace.put_goal(&goal) {
        tracing::warn!(chat = %chat_id, %error, "pausing a goal for a scheduled message failed");
    }
}

/// Change `chat_id`'s goal if it is still the active goal of `epoch`: the
/// person may have paused, resumed or replaced it since the loop looked.
fn update_active(
    workspace: &WorkspaceHost,
    chat_id: &str,
    epoch: DateTime<Utc>,
    change: impl FnOnce(&mut SessionGoal),
) -> Option<SessionGoal> {
    let _writes = lock(&WRITES);
    let mut goal = workspace
        .goal(chat_id)
        .filter(|goal| goal.is_active() && goal.started_at == epoch)?;
    change(&mut goal);
    match workspace.put_goal(&goal) {
        Ok(()) => Some(goal),
        Err(error) => {
            tracing::warn!(chat = %chat_id, %error, "writing a goal failed");
            None
        }
    }
}

/// The continuation the loop sent and is waiting on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Sent {
    pub message_id: String,
    pub command_id: String,
    pub at: DateTime<Utc>,
}

/// What the host keeps per session between looks. Belongs to one goal's
/// `startedAt` ([`Track::epoch`]); a resume or a new goal starts it over.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Track {
    pub epoch: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    /// The last turn end looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handled: Option<DateTime<Utc>>,
    /// A turn was running at the last look.
    #[serde(default)]
    pub busy: bool,
    /// Goal turns in a row that ended with no tool call.
    #[serde(default)]
    pub quiet: u32,
}

impl Track {
    /// Whether the engine stopping now cuts a turn of this goal.
    fn mid_turn(&self) -> bool {
        self.busy || self.sent.is_some()
    }
}

/// The latest turn end on a session's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TurnEnd {
    pub finished_at: DateTime<Utc>,
    pub status: DoneStatus,
    /// A usage-limit wait sits on it (Q8), which sends the turn again.
    pub limited: bool,
}

/// What the loop sees of a session, read before [`decide`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Observation {
    /// Working, or waiting on an approval or a question.
    pub busy: bool,
    pub last_end: Option<TurnEnd>,
    /// A message the loop didn't send, since the goal started, or one queued.
    pub foreign_message: bool,
    /// The latest Stop since the goal started.
    pub stop_at: Option<DateTime<Utc>>,
    pub plan_mode: bool,
    /// For a goal turn that just ended: whether it called any tool.
    pub used_tools: Option<bool>,
    /// The continuation's command was rejected or expired.
    pub sent_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Wait,
    Pause(GoalPause),
    Send,
}

/// One look at an active goal: update `track`, and say what to do.
pub(crate) fn decide(
    goal: &SessionGoal,
    track: &mut Track,
    seen: &Observation,
    now: DateTime<Utc>,
) -> Step {
    if track.epoch != Some(goal.started_at) {
        // Turns that ended before the goal (re)started aren't its business.
        *track = Track {
            epoch: Some(goal.started_at),
            handled: seen
                .last_end
                .map(|end| end.finished_at)
                .filter(|at| *at <= goal.started_at),
            ..Track::default()
        };
    }
    if seen.foreign_message {
        return Step::Pause(GoalPause::UserMessage);
    }
    if seen.busy {
        track.busy = true;
        return Step::Wait;
    }
    let ended = seen.last_end.filter(|end| {
        track
            .handled
            .is_none_or(|handled| end.finished_at > handled)
    });
    if let Some(end) = ended {
        // Q8 sends the turn again; the end of that one is what counts.
        if end.limited {
            return Step::Wait;
        }
        track.handled = Some(end.finished_at);
        track.busy = false;
        let sent = track.sent.take();
        match end.status {
            DoneStatus::Errored => return Step::Pause(GoalPause::Failed),
            DoneStatus::Interrupted => {
                let began = sent.as_ref().map_or(goal.started_at, |sent| sent.at);
                let stopped = seen.stop_at.is_some_and(|at| at >= began);
                return Step::Pause(if stopped {
                    GoalPause::Stopped
                } else {
                    GoalPause::TimedOut
                });
            }
            DoneStatus::Completed if sent.is_some() => {
                if seen.used_tools == Some(true) {
                    track.quiet = 0;
                } else {
                    track.quiet += 1;
                }
                if track.quiet >= QUIET_TURNS {
                    return Step::Pause(GoalPause::NoProgress);
                }
            }
            DoneStatus::Completed => {}
        }
    }
    if track.sent.is_some() {
        return if seen.sent_failed {
            track.sent = None;
            Step::Pause(GoalPause::Failed)
        } else {
            Step::Wait
        };
    }
    if seen.plan_mode {
        return Step::Pause(GoalPause::PlanMode);
    }
    if let Some(reason) = goal.budget_stop(now) {
        return Step::Pause(reason);
    }
    Step::Send
}

/// Whether the turn that `message_id` started called any tool.
fn used_tools(entries: &[SessionMessageEntry], message_id: &str) -> bool {
    let Some(at) = entries.iter().position(|entry| entry.id == message_id) else {
        return false;
    };
    entries[at + 1..]
        .iter()
        .take_while(|entry| entry.role != MessageRole::User)
        .flat_map(|entry| &entry.parts)
        .any(|part| matches!(part, MessagePart::Tool { .. }))
}

/// A Run or Steer someone other than this loop sent at or after `since_ms`.
fn foreign_message(commands: &[SessionCommandEntry], since_ms: i64) -> bool {
    commands
        .iter()
        .filter(|command| command.issued_at >= since_ms)
        .any(|command| match &command.payload {
            SessionCommandPayload::Run { request, .. } => !is_continuation(&request.prompt),
            SessionCommandPayload::Steer { prompt, .. } => !is_continuation(prompt),
            _ => false,
        })
}

/// A Run or Steer in the ledger the host hasn't started yet: a turn on its
/// way. A new session's first prompt sits here when the composer sets the
/// goal right behind it (DAN-108); the session still reads as idle, and a
/// continuation sent now would race that prompt.
pub(crate) fn turn_on_its_way(commands: &[SessionCommandEntry]) -> bool {
    commands.iter().any(|command| {
        matches!(command.status, SessionCommandStatus::Pending)
            && matches!(
                command.payload,
                SessionCommandPayload::Run { .. } | SessionCommandPayload::Steer { .. }
            )
    })
}

fn latest_stop(commands: &[SessionCommandEntry], since_ms: i64) -> Option<DateTime<Utc>> {
    commands
        .iter()
        .filter(|command| command.issued_at >= since_ms)
        .filter(|command| matches!(command.payload, SessionCommandPayload::Interrupt {}))
        .map(|command| command.issued_at)
        .max()
        .and_then(DateTime::from_timestamp_millis)
}

/// The Run of a turn the host starts by itself (a goal's next turn, an
/// outcome's work, `crate::hive_outcome`): as a queued message goes, with the
/// chat's config and the last run's approval setting and worktree. It never
/// widens a session's permissions.
pub(crate) fn host_turn_request(
    workspace: &WorkspaceHost,
    doc_host: &DocHost,
    sessions: &SessionsEngine,
    chat: &Chat,
    prompt: &str,
) -> Result<halterio_proto::RunRequest, String> {
    let mut request = doc_host
        .request_from_chat_row(&chat.id, prompt)
        .ok_or("the session has no settings to run with")?;
    if let Some(previous) = sessions.last_request(&chat.id) {
        request.auto_approve = previous.auto_approve;
        request.worktree = previous.worktree;
    }
    if request.cwd.is_empty() {
        request.cwd = chat
            .space_id
            .as_deref()
            .and_then(|space| workspace.space(space).ok().flatten())
            .map(|space| space.path)
            .ok_or("the session has no folder")?;
    }
    if let Some(account) = chat.config.as_ref().and_then(|c| c.account.clone()) {
        request.account = Some(account);
    }
    Ok(request)
}

#[derive(Clone)]
pub struct Goals {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    doc_host: DocHost,
    sessions: SessionsEngine,
    store_path: PathBuf,
    tracks: Mutex<BTreeMap<String, Track>>,
    shutdown: CancellationToken,
}

impl Goals {
    /// `sessions` is this device's own watch: the loop only drives sessions
    /// it hosts. An active goal that was mid-turn when the engine stopped
    /// pauses here, before the first look.
    pub fn start(
        workspace: WorkspaceHost,
        doc_host: DocHost,
        sessions: SessionsEngine,
        store_root: &Path,
    ) -> Self {
        let store_path = store_root.join(STORE_FILE);
        let tracks: BTreeMap<String, Track> = std::fs::read(&store_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let service = Self {
            inner: Arc::new(Inner {
                workspace,
                doc_host,
                sessions,
                store_path,
                tracks: Mutex::new(tracks),
                shutdown: CancellationToken::new(),
            }),
        };
        // A held boot (`boot_hold`) touches no goal until it is released.
        if !service.inner.workspace.boot_hold().held() {
            service.pause_cut_off_turns(Utc::now());
        }
        let watch = service.inner.sessions.watch_sessions();
        tokio::spawn(service.clone().run(watch));
        service
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// Carry out a `Goal` action, as the RPC does.
    pub fn act(&self, chat_id: &str, action: GoalAction) -> Result<Option<SessionGoal>, String> {
        // The person's own word: a held boot (`boot_hold`) lets it go on.
        self.inner.workspace.boot_hold().wake(chat_id);
        act(&self.inner.workspace, chat_id, action, Utc::now())
    }

    fn pause_cut_off_turns(&self, now: DateTime<Utc>) {
        let goals = self
            .inner
            .workspace
            .watch_sidebar_preferences()
            .borrow()
            .goals
            .clone();
        let mut tracks = lock(&self.inner.tracks);
        let hold = self.inner.workspace.boot_hold();
        // One the person woke while the boot was held is this engine's own.
        for goal in goals
            .iter()
            .filter(|goal| goal.is_active() && !hold.woken(&goal.session_id))
        {
            let cut_off = tracks
                .get(&goal.session_id)
                .is_some_and(|track| track.epoch == Some(goal.started_at) && track.mid_turn());
            if cut_off && self.hosts(&goal.session_id).is_some() {
                tracing::info!(chat = %goal.session_id, "a goal's turn was cut off by a restart");
                update_active(
                    &self.inner.workspace,
                    &goal.session_id,
                    goal.started_at,
                    |g| g.pause(GoalPause::Restarted, now),
                );
                tracks.remove(&goal.session_id);
            }
        }
        self.save(&tracks);
    }

    fn save(&self, tracks: &BTreeMap<String, Track>) {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.inner.store_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let temp = self.inner.store_path.with_extension("json.tmp");
            std::fs::write(&temp, serde_json::to_vec_pretty(tracks)?)?;
            std::fs::rename(temp, &self.inner.store_path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving goal turns failed");
        }
    }

    async fn run(self, mut sessions: watch::Receiver<Vec<Session>>) {
        let hold = self.inner.workspace.boot_hold();
        let mut held = hold.held();
        let mut preferences = self.inner.workspace.watch_sidebar_preferences();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                changed = sessions.changed() => if changed.is_err() { return },
                changed = preferences.changed() => if changed.is_err() { return },
                _ = tick.tick() => {}
            }
            if held && !hold.held() {
                held = false;
                self.pause_cut_off_turns(Utc::now());
            }
            let sessions = sessions.borrow_and_update().clone();
            let goals = preferences.borrow_and_update().goals.clone();
            self.step(&sessions, &goals, Utc::now());
        }
    }

    /// The chat, when this device hosts it and it may have a goal.
    fn hosts(&self, chat_id: &str) -> Option<Chat> {
        self.inner
            .workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .filter(|chat| {
                chat.device_id == self.inner.workspace.device_id()
                    && !chat.archived
                    && chat.parent_chat_id.is_none()
            })
    }

    /// Whether the loop may act on `goal` (security audit 2026-12-05, RC-3):
    /// with "Allow older Halterio apps" off, only a goal row this engine
    /// wrote, exactly as it wrote it. Anyone with the account's token can
    /// write the registry, and the turns a goal starts are this host's own.
    fn trusted(&self, goal: &SessionGoal) -> bool {
        let Some(gate) = self.inner.doc_host.row_gate() else {
            return true;
        };
        if gate.allow_older_apps() || self.inner.workspace.wrote_goal(goal) {
            return true;
        }
        tracing::warn!(chat = %goal.session_id,
            "goals: ignoring a goal row this computer didn’t write");
        false
    }

    /// Look at every active goal once, as of `now`.
    pub(crate) fn step(&self, sessions: &[Session], goals: &[SessionGoal], now: DateTime<Utc>) {
        let mut tracks = lock(&self.inner.tracks);
        let before = tracks.clone();
        tracks.retain(|chat_id, _| goals.iter().any(|goal| &goal.session_id == chat_id));
        let hold = self.inner.workspace.boot_hold();
        for goal in goals
            .iter()
            .filter(|goal| goal.is_active() && !hold.holds(&goal.session_id))
        {
            let Some(chat) = self.hosts(&goal.session_id) else {
                continue;
            };
            if !self.trusted(goal) {
                continue;
            }
            let session = sessions.iter().find(|s| s.chat_id == chat.id);
            let mut track = tracks.get(&chat.id).cloned().unwrap_or_default();
            let seen = self.observe(&chat, goal, &track, session);
            match decide(goal, &mut track, &seen, now) {
                // A paused bug (H11) takes no turn nobody typed: the goal
                // stays active and this look is taken again after its resume,
                // so nothing is counted meanwhile.
                Step::Send
                    if crate::hive_threads::is_paused_lead(&self.inner.workspace, &chat.id) =>
                {
                    continue;
                }
                Step::Wait => {}
                Step::Pause(reason) => {
                    tracing::info!(chat = %chat.id, ?reason, "goal paused");
                    update_active(&self.inner.workspace, &chat.id, goal.started_at, |g| {
                        g.pause(reason, now)
                    });
                }
                Step::Send => match self.send(&chat, goal, now) {
                    Ok(Some(sent)) => track.sent = Some(sent),
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(chat = %chat.id, %error, "sending a goal's next turn failed");
                        update_active(&self.inner.workspace, &chat.id, goal.started_at, |g| {
                            g.pause(GoalPause::Failed, now)
                        });
                    }
                },
            }
            tracks.insert(chat.id.clone(), track);
        }
        if *tracks != before {
            self.save(&tracks);
        }
    }

    fn observe(
        &self,
        chat: &Chat,
        goal: &SessionGoal,
        track: &Track,
        session: Option<&Session>,
    ) -> Observation {
        let busy = session.is_some_and(|session| {
            matches!(
                session.status,
                SessionStatus::Working | SessionStatus::AwaitingInput
            )
        }) || self.inner.sessions.turn_in_flight(&chat.id);
        let last_end = session
            .and_then(|session| session.last_turn_outcome)
            .map(|outcome| TurnEnd {
                finished_at: outcome.finished_at,
                status: outcome.status,
                // A pending retry after a provider error (IM20) is Q8's
                // resume all over: the retried turn's end is what counts.
                limited: outcome.limit.is_some()
                    || outcome.retry.is_some_and(|retry| retry.state.pending()),
            });
        let plan_mode = chat
            .config
            .as_ref()
            .is_some_and(|config| in_plan_mode(&config.model_options));
        let Ok(handle) = self.inner.doc_host.open(&chat.id) else {
            // Without its ledger nothing can be told apart: wait.
            return Observation {
                busy: true,
                ..Observation::default()
            };
        };
        let doc = handle.doc();
        let commands = doc.read_commands().unwrap_or_default();
        let since = goal.started_at.timestamp_millis();
        // A message scheduled for later (IM14) pauses the goal when it goes,
        // not while it waits.
        let now_ms = Utc::now().timestamp_millis();
        let queued = doc
            .read_queue()
            .is_ok_and(|queue| queue.iter().any(|row| !row.waiting(now_ms)));
        let sent_failed = track.sent.as_ref().is_some_and(|sent| {
            commands.iter().any(|command| {
                command.id == sent.command_id
                    && matches!(
                        command.status,
                        SessionCommandStatus::Rejected
                            | SessionCommandStatus::Expired
                            | SessionCommandStatus::Superseded
                            | SessionCommandStatus::Cancelled
                    )
            })
        });
        let fresh_end = last_end.filter(|end| {
            end.status == DoneStatus::Completed
                && track
                    .handled
                    .is_none_or(|handled| end.finished_at > handled)
        });
        let used_tools = match (&track.sent, fresh_end) {
            (Some(sent), Some(_)) => doc
                .read_entries()
                .ok()
                .map(|entries| used_tools(&entries, &sent.message_id)),
            _ => None,
        };
        Observation {
            busy: busy || turn_on_its_way(&commands),
            last_end,
            foreign_message: queued || foreign_message(&commands, since),
            stop_at: latest_stop(&commands, since),
            plan_mode,
            used_tools,
            sent_failed,
        }
    }

    /// Count the next turn and send its continuation. `None` when the goal
    /// changed under the loop.
    fn send(
        &self,
        chat: &Chat,
        goal: &SessionGoal,
        now: DateTime<Utc>,
    ) -> Result<Option<Sent>, String> {
        let Some(goal) = update_active(&self.inner.workspace, &chat.id, goal.started_at, |g| {
            g.turns_used += 1
        }) else {
            return Ok(None);
        };
        let prompt = continuation_prompt(&goal, goal.turns_used, now);
        let request = host_turn_request(
            &self.inner.workspace,
            &self.inner.doc_host,
            &self.inner.sessions,
            chat,
            &prompt,
        )?;
        let message_id = uuid::Uuid::new_v4().to_string();
        let command_id = self
            .inner
            .doc_host
            .queue_command(
                &chat.id,
                SessionCommandPayload::Run {
                    request,
                    message_id: message_id.clone(),
                },
            )
            .map_err(|error| error.to_string())?;
        tracing::info!(chat = %chat.id, turn = goal.turns_used, "goal turn sent");
        Ok(Some(Sent {
            message_id,
            command_id,
            at: now,
        }))
    }
}

#[cfg(test)]
#[path = "goals_tests.rs"]
mod tests;
