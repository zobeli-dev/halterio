//! A bug's outcome on its host (H20, docs/design/hive.md §10): one number it
//! tries to move, measured by the host and not by the bug.
//!
//! - **What it acts on is a file here**, `hive-outcomes.json` beside the
//!   engine's other stores ([`Kept`]). The synced `hive-outcome:` row is a
//!   copy for the views, and only ever written from the file: a row that
//!   says anything else (forged, or stale) is written over, and nothing in
//!   it is run, counted or believed. The command came in
//!   `ApproveHiveOutcome`, from the person, and so did the folder it runs in:
//!   the bug's project at that moment.
//! - **Two approvals.** The bug proposes ([`HiveOutcomes::act`]); the person
//!   approves the exact command ([`HiveOutcomes::approve`]) and later sets
//!   the goal. The gate (`rpc/agent_gate.rs`) holds an agent to its own bug,
//!   and to proposing.
//! - **Measuring** runs the command as an automation's script check runs
//!   (`automations::proc`), one at a time a bug, `every` after the last
//!   attempt, never while the bug is paused, settled or its project's folder
//!   is gone, and never again once a run held to Can edit worked for the bug
//!   after the approval (`decide::distrust`): it could have changed a script
//!   the command runs. The engine's stop ends it with everything it started,
//!   as if it hadn't been tried.
//! - **Work turns**: at most one a day, the first as soon as the goal is set,
//!   when the bug and its crew are idle and nothing waits ([`Seen`]). Sent as
//!   a goal's next turn is (`goals::host_turn_request`), once across a
//!   restart: the Run's message id is saved before it is queued.
//! - **The budget** counts the turns nobody typed (`starter`): the bug's, its
//!   conversations' and its crew's, as each one ends. Spent, no more work,
//!   and [`HiveOutcomes::crew_refusal`] for a crew session the bug starts by
//!   itself.
//!
//! The rules are in `decide`, without the engine. The loop runs where
//! automations do ([`HiveOutcomes::start`]); it wakes when the sessions or
//! the registry change, and every [`TICK`] while something is measured.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_doc::SessionCommandPayload;
use halterio_proto::goals::in_plan_mode;
use halterio_proto::hive::{
    ApproveOutcome, HiveOutcome, OutcomeAction, OutcomeStatus, outcome_work_prompt,
};
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{Chat, Session};
use serde::Deserialize;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::DocHost;
use crate::sessions::SessionsEngine;
use crate::workspace_host::WorkspaceHost;

mod decide;
mod guide;
mod starter;

use decide::{Kept, Moment, Seen, Sending};
pub(crate) use guide::guide_section;
pub(crate) use starter::person_started;

pub const STORE_FILE: &str = "hive-outcomes.json";

/// How often the schedule is looked at while something is measured.
const TICK: Duration = Duration::from_secs(30);

/// How long the engine's stop waits for a measurement to end.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// `HiveOutcome` RPC params.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Params {
    pub chat_id: String,
    pub action: OutcomeAction,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A turn running now, and whether the person started it: asked when it
/// starts, because a message sent into it would answer for it later.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Turn {
    started_at: DateTime<Utc>,
    person: bool,
    /// The message that started it, when its transcript is here.
    message: Option<String>,
    /// The session's last finished turn as this one ran.
    completed: Option<String>,
}

impl Turn {
    /// Whether `next` is this turn with a newer start: a session that was
    /// still warm says it is working when a message is sent to it, and again
    /// when the agent takes it.
    fn is_same(&self, next: &Turn) -> bool {
        match (&self.message, &next.message) {
            (Some(message), Some(next)) => message == next,
            _ => self.completed == next.completed,
        }
    }
}

struct Measuring {
    outcome_id: String,
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Clone)]
pub struct HiveOutcomes {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    doc_host: DocHost,
    sessions: SessionsEngine,
    /// This device's sessions and the ones it hears about: a bug's crew may
    /// work elsewhere.
    merged: watch::Receiver<Vec<Session>>,
    store_path: PathBuf,
    /// By bug. Held over each change, its save and its row.
    kept: Mutex<BTreeMap<String, Kept>>,
    running: Mutex<HashMap<String, Turn>>,
    measuring: Mutex<HashMap<String, Measuring>>,
    /// An action or a measurement changed something: look again.
    changed: Notify,
    shutdown: CancellationToken,
    started: AtomicBool,
}

/// The services of this process by data folder, for the guide's section
/// (`guide`): it tells the bug what the file says, not what the row does.
fn services() -> &'static Mutex<HashMap<PathBuf, Weak<Inner>>> {
    static SERVICES: OnceLock<Mutex<HashMap<PathBuf, Weak<Inner>>>> = OnceLock::new();
    SERVICES.get_or_init(Default::default)
}

/// The outcome the host with `data_dir` keeps for `bug`.
fn kept_outcome(data_dir: &Path, bug: &str) -> Option<HiveOutcome> {
    let inner = lock(services()).get(data_dir).and_then(Weak::upgrade)?;
    let kept = lock(&inner.kept);
    kept.get(bug).map(|kept| kept.outcome.clone())
}

fn read_store(path: &Path) -> BTreeMap<String, Kept> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "reading the bugs' outcomes failed");
            }
            return BTreeMap::new();
        }
    };
    let mut kept: BTreeMap<String, Kept> = match serde_json::from_slice(&bytes) {
        Ok(kept) => kept,
        Err(error) => {
            // Kept beside it: what the person approved isn't thrown away
            // for a file this engine can't read.
            tracing::warn!(%error, "the bugs' outcomes can't be read; starting without them");
            let _ = std::fs::rename(path, path.with_extension("json.unreadable"));
            return BTreeMap::new();
        }
    };
    for kept in kept.values_mut().filter(|kept| kept.outcome.measuring) {
        // The engine went without its stop. It counts as an attempt, so a
        // command that takes the computer down doesn't do it at every start.
        kept.outcome.measuring = false;
        kept.attempted_before = None;
        kept.outcome.failure = Some("Halterio stopped while it was being measured.".into());
        kept.outcome.failures = kept.outcome.failures.saturating_add(1);
    }
    kept
}

impl HiveOutcomes {
    /// Answers the RPCs at once; the loop starts with [`Self::start`].
    pub fn new(
        workspace: WorkspaceHost,
        doc_host: DocHost,
        sessions: SessionsEngine,
        store_root: &Path,
        data_dir: &Path,
    ) -> Self {
        let store_path = store_root.join(STORE_FILE);
        let merged = workspace.merged_sessions_watch(sessions.watch_sessions());
        let inner = Arc::new(Inner {
            workspace,
            doc_host,
            sessions,
            merged,
            kept: Mutex::new(read_store(&store_path)),
            store_path,
            running: Mutex::default(),
            measuring: Mutex::default(),
            changed: Notify::new(),
            shutdown: CancellationToken::new(),
            started: AtomicBool::new(false),
        });
        let mut services = lock(services());
        services.retain(|_, service| service.strong_count() > 0);
        services.insert(data_dir.to_owned(), Arc::downgrade(&inner));
        drop(services);
        Self { inner }
    }

    /// Measure, count and send work from now on.
    pub fn start(&self) {
        if !self.inner.started.swap(true, Ordering::SeqCst) {
            tokio::spawn(self.clone().run());
        }
    }

    /// Stop, and end what is being measured.
    pub async fn shutdown(&self) {
        self.inner.shutdown.cancel();
        let tasks: Vec<_> = lock(&self.inner.measuring)
            .values_mut()
            .filter_map(|measuring| measuring.task.take())
            .collect();
        let _ = tokio::time::timeout(STOP_GRACE, futures::future::join_all(tasks)).await;
    }

    async fn run(self) {
        let mut sessions = self.inner.merged.clone();
        let mut preferences = self.inner.workspace.watch_sidebar_preferences();
        let mut chats = self.inner.workspace.watch_chats();
        loop {
            let live = sessions.borrow_and_update().clone();
            preferences.borrow_and_update();
            chats.borrow_and_update();
            let waiting = self.step(&live, &Moment::here());
            let tick = async {
                if waiting {
                    tokio::time::sleep(TICK).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                changed = sessions.changed() => if changed.is_err() { return },
                changed = preferences.changed() => if changed.is_err() { return },
                changed = chats.changed() => if changed.is_err() { return },
                () = self.inner.changed.notified() => {}
                () = tick => {}
            }
        }
    }

    /// Write the file. The error is a sentence: what the person or the agent
    /// asked for didn't happen.
    fn save(&self, kept: &BTreeMap<String, Kept>) -> Result<(), String> {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.inner.store_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let temp = self.inner.store_path.with_extension("json.tmp");
            std::fs::write(&temp, serde_json::to_vec_pretty(kept)?)?;
            std::fs::rename(temp, &self.inner.store_path)
        };
        write().map_err(|error| {
            tracing::warn!(%error, "saving the bugs' outcomes failed");
            "Halterio couldn’t save it on that computer. Try again.".to_owned()
        })
    }

    /// `bug`'s row says what the file says.
    fn publish(&self, bug: &str, kept: Option<&Kept>) {
        match kept {
            Some(kept) => {
                if let Err(error) = self.inner.workspace.put_hive_outcome(&kept.outcome) {
                    tracing::warn!(%bug, %error, "publishing a bug's outcome failed");
                }
            }
            None => {
                self.inner.workspace.clear_hive_outcome(bug);
            }
        }
    }

    /// The bug `chat_id` is, or is a conversation of, when its session is
    /// here.
    fn bug_here(&self, chat_id: &str) -> Result<Chat, String> {
        let workspace = &self.inner.workspace;
        let bug = crate::hive_threads::lead_of(workspace, chat_id)
            .ok_or("That session isn’t in the Hive.")?
            .bug_id;
        let chat = workspace
            .chat(&bug)
            .ok()
            .flatten()
            .ok_or("That session no longer exists.")?;
        if chat.device_id != workspace.device_id() {
            return Err("Only the computer running this bug keeps its outcome.".into());
        }
        Ok(chat)
    }

    /// The bug's project's folder, when it is here.
    fn project_folder(&self, bug: &Chat) -> Option<String> {
        bug.space_id
            .as_deref()
            .and_then(|space| self.inner.workspace.space(space).ok().flatten())
            .filter(|space| space.device_id == self.inner.workspace.device_id())
            .map(|space| space.path)
            // A bug without a project has the folder it was given.
            .or_else(|| bug.space_id.is_none().then(|| bug.cwd.clone()).flatten())
            .filter(|folder| Path::new(folder).is_dir())
    }

    /// Carry out a `HiveOutcome` action on `chat_id`'s bug. Returns the
    /// outcome as it now stands.
    pub fn act(
        &self,
        chat_id: &str,
        action: OutcomeAction,
    ) -> Result<Option<HiveOutcome>, String> {
        let bug = self.bug_here(chat_id)?;
        let at = Moment::here();
        let mut all = lock(&self.inner.kept);
        if matches!(action, OutcomeAction::Get) {
            return Ok(all.get(&bug.id).map(|kept| kept.outcome.clone()));
        }
        if let Some(kept) = all.get_mut(&bug.id)
            && self.distrust(kept, &self.family_now(&bug.id))
        {
            let _ = self.save(&all);
            self.publish(&bug.id, all.get(&bug.id));
            self.stop_measuring(&bug.id);
        }
        let mut kept = all.get(&bug.id).cloned();
        let before = kept.as_ref().map(|kept| kept.outcome.id.clone());
        let measure = decide::act(
            &mut kept,
            &bug.id,
            action,
            || uuid::Uuid::new_v4().to_string(),
            &at,
        )?;
        if measure && let Some(kept) = &kept {
            self.can_measure(kept)?;
        }
        self.keep(&mut all, &bug.id, kept)?;
        if all.get(&bug.id).map(|kept| &kept.outcome.id) != before.as_ref() {
            self.stop_measuring(&bug.id);
        }
        if measure {
            self.measure(&mut all, &bug.id, at.now);
        }
        self.inner.changed.notify_one();
        Ok(all.get(&bug.id).map(|kept| kept.outcome.clone()))
    }

    /// The person approved the measurement (`ApproveHiveOutcome`): the host
    /// keeps exactly the command sent here, and measures at once.
    pub fn approve(&self, approved: &ApproveOutcome) -> Result<Option<HiveOutcome>, String> {
        let bug = self.bug_here(&approved.chat_id)?;
        let folder = self
            .project_folder(&bug)
            .ok_or("This bug’s project folder isn’t on its computer, so there is nowhere to measure.")?;
        // The folder comes from a synced row: held to what this host lets
        // such a row start (RC-3), as the bug's own turns are.
        self.inner
            .doc_host
            .guard_row_folder(&bug.id, bug.space_id.as_deref(), &folder)?;
        // The person approved it for the folder they were shown.
        if approved.folder.as_deref().is_some_and(|shown| shown != folder) {
            return Err(format!(
                "This bug’s project is in another folder now: {folder}. Look at it again."
            ));
        }
        self.not_held(&bug.id)?;
        // Read before the look: a run that starts after it counts.
        let enforcement = self.inner.sessions.enforcement();
        let edits = enforcement.edits();
        if self
            .family_now(&bug.id)
            .iter()
            .any(|chat| enforcement.edited_since(chat, edits))
        {
            return Err("A session of this bug that is held to Can edit is working now. Approve \
it when that has ended."
                .into());
        }
        let mut all = lock(&self.inner.kept);
        let mut kept = all.get(&bug.id).cloned();
        decide::approve(&mut kept, approved, folder)?;
        if let Some(kept) = &mut kept {
            kept.approved_edits = edits;
        }
        self.keep(&mut all, &bug.id, kept)?;
        if all.get(&bug.id).is_some_and(|kept| self.can_measure(kept).is_ok()) {
            self.measure(&mut all, &bug.id, Utc::now());
        }
        self.inner.changed.notify_one();
        Ok(all.get(&bug.id).map(|kept| kept.outcome.clone()))
    }

    /// Put `kept` in the file, then in the row. Nothing changes when the
    /// file can't be written.
    fn keep(
        &self,
        all: &mut BTreeMap<String, Kept>,
        bug: &str,
        kept: Option<Kept>,
    ) -> Result<(), String> {
        let before = match kept {
            Some(kept) => all.insert(bug.to_owned(), kept),
            None => all.remove(bug),
        };
        if let Err(error) = self.save(all) {
            match before {
                Some(before) => all.insert(bug.to_owned(), before),
                None => all.remove(bug),
            };
            return Err(error);
        }
        self.publish(bug, all.get(bug));
        Ok(())
    }

    /// A bug held to Read only or Can edit could change a script in its
    /// project that then runs outside what holds it, so it isn't measured.
    fn not_held(&self, bug: &str) -> Result<(), String> {
        if self.inner.sessions.enforcement().level_of(bug).is_some() {
            return Err("This bug is held to Read only or Can edit, so Halterio runs no \
measurement for it."
                .into());
        }
        Ok(())
    }

    /// Stop trusting `kept`'s approval when a session of its `family` ran
    /// held to Can edit since. True when it was trusted until now.
    fn distrust(&self, kept: &mut Kept, family: &HashSet<String>) -> bool {
        let enforcement = self.inner.sessions.enforcement();
        let changed = kept.measured()
            && !kept.distrusted
            && family
                .iter()
                .any(|chat| enforcement.edited_since(chat, kept.approved_edits));
        if changed {
            tracing::warn!(bug = %kept.outcome.session_id, "a held run could have changed a measurement; stopped measuring");
            decide::distrust(kept);
        }
        changed
    }

    /// Whether `kept` can be measured now, or why not.
    fn can_measure(&self, kept: &Kept) -> Result<(), String> {
        let bug = &kept.outcome.session_id;
        if kept.distrusted {
            return Err(decide::DISTRUSTED.into());
        }
        self.not_held(bug)?;
        if crate::hive_pause::paused(&self.inner.workspace.hive_bugs(), bug) {
            return Err("The bug is paused. Resume it to measure.".into());
        }
        if !kept.folder.as_deref().is_some_and(|folder| Path::new(folder).is_dir()) {
            return Err("The project folder it is measured in is gone.".into());
        }
        Ok(())
    }

    /// Start measuring `bug`, unless it is being measured.
    fn measure(&self, all: &mut BTreeMap<String, Kept>, bug: &str, now: DateTime<Utc>) {
        let mut measuring = lock(&self.inner.measuring);
        if measuring.contains_key(bug) || self.inner.shutdown.is_cancelled() {
            return;
        }
        let Some(kept) = all.get_mut(bug) else {
            return;
        };
        let Some(folder) = kept.folder.clone() else {
            return;
        };
        decide::begin(kept, now);
        let outcome = kept.outcome.clone();
        // Saved first: a command that takes the computer down is an attempt.
        if self.save(all).is_err() {
            if let Some(kept) = all.get_mut(bug) {
                decide::finish(kept, None, &[], now);
            }
            return;
        }
        self.publish(bug, all.get(bug));
        let stop = self.inner.shutdown.child_token();
        let service = self.clone();
        let (id, stopped, of) = (outcome.id.clone(), stop.clone(), bug.to_owned());
        let task = tokio::spawn(async move {
            let timeout = Duration::from_secs(u64::from(outcome.timeout_secs));
            let run = crate::automations::proc::shell_whole(
                "measurement",
                &outcome.command,
                Path::new(&folder),
                timeout,
            );
            let result = tokio::select! {
                biased;
                () = stopped.cancelled() => None,
                result = run => Some(result),
            };
            service.measured(&of, &outcome.id, result);
        });
        measuring.insert(
            bug.to_owned(),
            Measuring {
                outcome_id: id,
                stop,
                task: Some(task),
            },
        );
    }

    /// A measurement of the outcome `id` ended.
    fn measured(&self, bug: &str, id: &str, result: Option<Result<String, String>>) {
        let mut all = lock(&self.inner.kept);
        let mut measuring = lock(&self.inner.measuring);
        let going = measuring
            .get(bug)
            .is_some_and(|running| running.outcome_id == id);
        if going {
            measuring.remove(bug);
        }
        drop(measuring);
        // Stopped while its result waited for the lock above: as if it hadn't
        // been tried. Recorded, it would replace why the approval ended.
        let result = result.filter(|_| going);
        let Some(kept) = all.get_mut(bug).filter(|kept| kept.outcome.id == id) else {
            return;
        };
        let environment: Vec<(String, String)> = std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        decide::finish(kept, result, &environment, Utc::now());
        tracing::info!(%bug, failed = kept.outcome.failure.is_some(), "measured a bug's outcome");
        // An unwritten file is only behind: the next change writes it all.
        let _ = self.save(&all);
        self.publish(bug, all.get(bug));
        drop(all);
        self.inner.changed.notify_one();
    }

    fn stop_measuring(&self, bug: &str) {
        // Out of the map now: another outcome may be measured before this
        // one's task has ended.
        if let Some(running) = lock(&self.inner.measuring).remove(bug) {
            running.stop.cancel();
        }
    }

    /// One look at every outcome kept here. True when there is one to look
    /// at again without a change.
    fn step(&self, sessions: &[Session], at: &Moment) -> bool {
        let workspace = &self.inner.workspace;
        let bugs = workspace.hive_bugs();
        let mut all = lock(&self.inner.kept);
        let before = all.clone();
        let chats = if all.is_empty() {
            Vec::new()
        } else {
            workspace.read_chats().unwrap_or_default()
        };
        let mut due = Vec::new();
        let mut work = Vec::new();
        let mut distrusted = Vec::new();
        for bug in before.keys() {
            let Some(chat) = chats.iter().find(|chat| chat.id == *bug) else {
                // In Recently deleted it may come back; deleted for good, or
                // a registry that hasn't loaded it.
                if workspace.chat_gone_for_good(bug) {
                    all.remove(bug);
                }
                continue;
            };
            if chat.device_id != workspace.device_id() {
                continue;
            }
            if halterio_proto::hive::bug(&bugs, bug).is_none() {
                all.remove(bug);
                continue;
            }
            let Some(kept) = all.get_mut(bug) else {
                continue;
            };
            let family = self.family(bug, &chats);
            if self.distrust(kept, &family) {
                distrusted.push(bug.clone());
            }
            decide::roll_week(&mut kept.outcome, at.today);
            decide::prune_counted(kept, at);
            if kept.outcome.status == OutcomeStatus::Active {
                self.count(kept, &family, sessions, at);
            }
            self.settle_sending(kept, bug);
            let seen = self.seen(chat, &family, sessions, &bugs, at.now);
            if !seen.paused
                && !seen.archived
                && decide::measure_due(kept, at.now)
                && self.can_measure(kept).is_ok()
            {
                due.push(bug.clone());
            } else if decide::may_work(kept, &seen, at)
                && (kept.sending.is_some() || decide::work_due(kept, at.now))
            {
                work.push(chat.clone());
            }
        }
        if *all != before {
            let _ = self.save(&all);
        }
        for bug in distrusted {
            self.stop_measuring(&bug);
        }
        for bug in before.keys().filter(|bug| !all.contains_key(*bug)) {
            tracing::info!(%bug, "dropped the outcome of a bug that is gone");
            self.stop_measuring(bug);
            self.publish(bug, None);
        }
        for bug in due {
            self.measure(&mut all, &bug, at.now);
        }
        for chat in work {
            self.send_work(&mut all, &chat, at);
        }
        self.correct_rows(&all, &chats);
        all.values().any(Kept::measured)
    }

    /// The rows of the bugs here say what the file says, whoever wrote them.
    fn correct_rows(&self, all: &BTreeMap<String, Kept>, chats: &[Chat]) {
        let workspace = &self.inner.workspace;
        for bug in all.keys() {
            if chats
                .iter()
                .any(|chat| chat.id == *bug && chat.device_id == workspace.device_id())
            {
                self.publish(bug, all.get(bug));
            }
        }
        for row in workspace.hive_outcomes() {
            if !all.contains_key(&row.session_id)
                && workspace
                    .chat(&row.session_id)
                    .ok()
                    .flatten()
                    .is_some_and(|chat| chat.device_id == workspace.device_id())
            {
                tracing::warn!(bug = %row.session_id, "dropped an outcome row this computer didn’t write");
                self.publish(&row.session_id, None);
            }
        }
    }

    fn family_now(&self, bug: &str) -> HashSet<String> {
        self.family(bug, &self.inner.workspace.read_chats().unwrap_or_default())
    }

    /// The bug's sessions: its own, its live conversations', and everything
    /// below them.
    fn family(&self, bug: &str, chats: &[Chat]) -> HashSet<String> {
        let mut family: HashSet<String> = crate::hive_threads::leads(&self.inner.workspace, bug)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        loop {
            let more: Vec<String> = chats
                .iter()
                .filter(|chat| {
                    !family.contains(&chat.id)
                        && chat
                            .parent_chat_id
                            .as_ref()
                            .is_some_and(|parent| family.contains(parent))
                })
                .map(|chat| chat.id.clone())
                .collect();
            if more.is_empty() {
                return family;
            }
            family.extend(more);
        }
    }

    /// Count the turns of `family` that ended since the last look.
    fn count(
        &self,
        kept: &mut Kept,
        family: &HashSet<String>,
        sessions: &[Session],
        at: &Moment,
    ) {
        let mut running = lock(&self.inner.running);
        for session in sessions
            .iter()
            .filter(|session| family.contains(&session.chat_id))
        {
            let chat = &session.chat_id;
            if let Some(started_at) = session.started_at {
                let before = running.get(chat);
                if before.is_none_or(|turn| turn.started_at != started_at) {
                    let mut next = self.turn(session, started_at);
                    if let Some(turn) = before {
                        if turn.is_same(&next) {
                            next.person = turn.person;
                        } else {
                            // The next turn began before anyone looked at the
                            // end of the last one: it ended all the same.
                            decide::count_end(kept, chat, turn.started_at, || turn.person, at);
                        }
                    }
                    running.insert(chat.clone(), next);
                }
                continue;
            }
            let Some(end) = session.last_turn_outcome else {
                continue;
            };
            // Sent again by Halterio (a usage limit, a provider error): the
            // end of that turn is what counts.
            if end.limit.is_some() || end.retry.is_some_and(|retry| retry.state.pending()) {
                running.remove(chat);
                continue;
            }
            let turn = running.remove(chat);
            decide::count_end(
                kept,
                chat,
                end.finished_at,
                || turn.map_or_else(|| self.person_started(chat), |turn| turn.person),
                at,
            );
        }
    }

    /// The turn `session` runs since `started_at`.
    fn turn(&self, session: &Session, started_at: DateTime<Utc>) -> Turn {
        let entries = self
            .inner
            .doc_host
            .open(&session.chat_id)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .unwrap_or_default();
        Turn {
            started_at,
            person: self.person_started(&session.chat_id),
            message: entries
                .into_iter()
                .rfind(|entry| entry.role == halterio_doc::MessageRole::User)
                .map(|entry| entry.id),
            completed: session.last_completed_turn.clone(),
        }
    }

    /// Whether the person started `chat`'s latest turn.
    fn person_started(&self, chat: &str) -> bool {
        let Ok(handle) = self.inner.doc_host.open(chat) else {
            return false;
        };
        let doc = handle.doc();
        starter::person_started(
            &doc.read_commands().unwrap_or_default(),
            &doc.read_entries().unwrap_or_default(),
        )
    }

    fn seen(
        &self,
        chat: &Chat,
        family: &HashSet<String>,
        sessions: &[Session],
        bugs: &[halterio_proto::hive::HiveBug],
        now: DateTime<Utc>,
    ) -> Seen {
        let working = self.inner.sessions.turn_in_flight(&chat.id)
            || sessions.iter().any(|session| {
                family.contains(&session.chat_id)
                    && matches!(
                        effective_indicator(Some(session), now),
                        Indicator::Working | Indicator::AwaitingInput
                    )
            });
        let mut seen = Seen {
            paused: crate::hive_pause::paused(bugs, &chat.id),
            archived: chat.archived,
            busy: working,
            queued: false,
            plan_mode: chat
                .config
                .as_ref()
                .is_some_and(|config| in_plan_mode(&config.model_options)),
            goal: self
                .inner
                .workspace
                .goal(&chat.id)
                .is_some_and(|goal| goal.is_active()),
        };
        if seen != Seen::default() {
            return seen;
        }
        // Without its ledger nothing can be told: wait.
        let Ok(handle) = self.inner.doc_host.open(&chat.id) else {
            seen.busy = true;
            return seen;
        };
        let doc = handle.doc();
        seen.busy = crate::goals::turn_on_its_way(&doc.read_commands().unwrap_or_default());
        // A message for later (IM14) doesn't hold it up until its time.
        let now_ms = now.timestamp_millis();
        seen.queued = doc
            .read_queue()
            .is_ok_and(|queue| queue.iter().any(|row| !row.waiting(now_ms)));
        seen
    }

    /// A work message on its way that is in the bug's commands went.
    fn settle_sending(&self, kept: &mut Kept, bug: &str) {
        let Some(sending) = &kept.sending else {
            return;
        };
        let went = self.inner.doc_host.open(bug).is_ok_and(|handle| {
            handle.doc().read_commands().is_ok_and(|commands| {
                commands.iter().any(|command| {
                    matches!(&command.payload, SessionCommandPayload::Run { message_id, .. }
                        if *message_id == sending.message_id)
                })
            })
        });
        if went || kept.outcome.status != OutcomeStatus::Active {
            kept.sending = None;
        }
    }

    /// Send `chat`'s bug to work on its outcome.
    fn send_work(&self, all: &mut BTreeMap<String, Kept>, chat: &Chat, at: &Moment) {
        let Some(kept) = all.get_mut(&chat.id) else {
            return;
        };
        let sending = kept.sending.clone().unwrap_or_else(|| Sending {
            message_id: uuid::Uuid::new_v4().to_string(),
        });
        let prompt = outcome_work_prompt(&kept.outcome, at.today);
        let request = match crate::goals::host_turn_request(
            &self.inner.workspace,
            &self.inner.doc_host,
            &self.inner.sessions,
            chat,
            &prompt,
        ) {
            Ok(request) => request,
            Err(error) => {
                tracing::warn!(bug = %chat.id, %error, "a bug can't be sent to work on its outcome");
                return;
            }
        };
        kept.worked_at = Some(at.now);
        kept.sending = Some(sending.clone());
        if self.save(all).is_err() {
            // Not sent without its id on disk: a restart would send it again.
            return;
        }
        let sent = self.inner.doc_host.queue_command(
            &chat.id,
            SessionCommandPayload::Run {
                request,
                message_id: sending.message_id,
            },
        );
        match sent {
            Ok(_) => {
                tracing::info!(bug = %chat.id, "sent a bug to work on its outcome");
                if let Some(kept) = all.get_mut(&chat.id) {
                    kept.sending = None;
                }
                let _ = self.save(all);
            }
            // It stays on its way: tried again on the next look.
            Err(error) => {
                tracing::warn!(bug = %chat.id, %error, "sending a bug to work on its outcome failed");
            }
        }
    }

    /// Why `parent` gets no new crew session an agent asks for: it leads a
    /// bug whose week's turns are spent, in a turn the person didn't start.
    pub fn crew_refusal(&self, parent: &str) -> Option<String> {
        let bug = crate::hive_threads::lead_of(&self.inner.workspace, parent)?.bug_id;
        let refusal = {
            let all = lock(&self.inner.kept);
            decide::crew_refusal(all.get(&bug)?, Moment::here().today)?
        };
        let started_at = self
            .inner
            .merged
            .borrow()
            .iter()
            .find(|session| session.chat_id == parent)
            .and_then(|session| session.started_at);
        let known = lock(&self.inner.running)
            .get(parent)
            .filter(|turn| Some(turn.started_at) == started_at)
            .map(|turn| turn.person);
        (!known.unwrap_or_else(|| self.person_started(parent))).then_some(refusal)
    }
}

#[cfg(test)]
#[path = "hive_outcome_tests.rs"]
mod tests;
