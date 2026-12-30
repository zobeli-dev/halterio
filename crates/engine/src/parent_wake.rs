//! Side chats report back to the parent agent that started them (Phase 7,
//! O3; `docs/design/agent-orchestration.md` §4 and §9).
//!
//! A parent can start children with `wait=false`, end its turn, and still hear
//! from them: when a child's turn finishes, stops on a question or fails, this
//! watcher sends the parent a short report as a new turn.
//!
//! - It runs on the PARENT's device, so the parent's own MCP server can tell
//!   it (`ParentWake seen`) that a wait already showed the parent a result,
//!   and the report for it is dropped.
//! - Only turns the parent drove are reported: the child's latest Run or
//!   Steer command must come from the parent agent. A person typing into the
//!   child takes it over, and the parent isn't woken.
//! - A report never steers a working parent. It waits for the parent's turn
//!   to end, and reports that come within [`COALESCE`] of each other go out
//!   as one message.
//! - Never to an archived parent, never past [`RATE_MAX`] reports in
//!   [`RATE_WINDOW`], and never with the setting off (`sideChatsReportBack`
//!   in `ui-settings.json`) or for a child created with `report: false`.
//! - The last reported turn per child is persisted, so a restart neither
//!   replays a report nor loses one for a turn that finished while the
//!   engine was down.
//!
//! A report carries the child's `report_result` (O5, `side_result.rs`) when
//! it reported one since the parent's last message, else its last reply.
//!
//! A child whose first Run the host rejected (a worktree it couldn't make)
//! has no session row, so the sessions never show it: [`ParentWake::step`]
//! reads the latest command of each new child without a row instead, and
//! reports a rejected one as `Failed` with the host's reason, once per
//! command ([`rejected_key`]).
//!
//! With side chats of side chats (O7, `orchestration.maxDepth` above 1), a
//! report goes to the child's own parent only, never further up: a
//! grandchild reports to the side chat that started it. That side chat's
//! turns still report to its parent when they end, including a turn a
//! report started ([`driver`] skips reports).
//!
//! A bug's question to another bug (H22) comes back through here too: its
//! answer is one more report, [`asks`] says when the asked turn has ended.
//!
//! A turn is identified by its completed outcome's `finishedAt`
//! ([`completion`]), not `lastCompletedTurn`: a turn the engine closes after
//! parking (a fast Claude turn) can finish without a `lastCompletedTurn`,
//! and every completion stamps exactly one outcome.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use halterio_doc::{MessagePart, MessageRole, SessionCommandPayload, SessionCommandStatus};
use halterio_proto::view::{Indicator, SESSION_STALE_MS, effective_indicator};
use halterio_proto::{Chat, RunRequest, SandboxLevel, Session};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::DocHost;
use crate::workspace_host::WorkspaceHost;

mod asks;

pub use asks::AskParams;
use asks::{Ask, AskEnd};

pub const STORE_FILE: &str = "parent-wake.json";
/// `ui-settings.json` key; absent means on.
pub const SETTING: &str = "sideChatsReportBack";
/// Reports this close together go to the parent as one message.
pub const COALESCE: Duration = Duration::from_secs(2);
/// How often the loop looks while reports wait: a parent can go idle, a bug
/// can be paused or the setting change with no watch to say so.
const TICK: Duration = Duration::from_millis(500);
/// How often the loop reads the commands of a new child with no session row,
/// whose first Run the host may still reject (a doc change no watch here sees).
const START_POLL: Duration = Duration::from_secs(2);
/// The longest the loop sleeps with nothing pending and no clock deadline: a
/// safety net only, as every change it reacts to comes through the watches.
const IDLE_FALLBACK: Duration = Duration::from_secs(30);
const RATE_WINDOW: Duration = Duration::from_secs(600);
pub const RATE_MAX: usize = 20;
/// How much of a child's last reply a report carries.
const REPLY_LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Finished,
    NeedsInput,
    Failed,
}

/// The key of `session`'s latest completed turn: its outcome's finish time.
pub fn completion(session: &Session) -> Option<String> {
    session
        .last_turn_outcome
        .as_ref()
        .filter(|o| o.status == halterio_proto::DoneStatus::Completed)
        .map(|o| completion_key(o.finished_at.timestamp_millis()))
}

/// [`completion`] from a finish time in epoch millis (`ParentWake seen`).
pub fn completion_key(finished_at_ms: i64) -> String {
    format!("done@{finished_at_ms}")
}

/// The key of a Run the host rejected before its turn started.
pub fn rejected_key(command_id: &str) -> String {
    format!("rejected@{command_id}")
}

/// A child's Run that never started a turn ([`ParentWake::rejected_start`]).
#[derive(Debug, Clone)]
struct RejectedStart {
    child: String,
    parent: String,
    /// [`rejected_key`] of the command.
    key: String,
    reason: String,
}

#[derive(Debug, Clone)]
struct Report {
    child: String,
    /// Who hears it: the child's parent, or the lead of the child's bug
    /// that drove the turn (H13, [`report_to`]).
    parent: String,
    kind: ReportKind,
    /// The completed turn a `Finished` report is about, or the
    /// [`rejected_key`] of a Run that never started.
    turn: Option<String>,
    /// Why the host rejected the child's Run, for a report about one.
    rejected: Option<String>,
    /// How the bug `child` answered `parent`'s question (H22), whose
    /// [`Ask::key`] `turn` is then.
    answer: Option<AskEnd>,
    at: Instant,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// Child → the last completed turn reported, seen or let go.
    #[serde(default)]
    handled: HashMap<String, String>,
    /// Children created with `report: false`.
    #[serde(default)]
    opted_out: HashSet<String>,
    /// Bugs' questions to other bugs, until the answer went (H22).
    #[serde(default)]
    asks: Vec<Ask>,
    /// By bug: when it asked in a turn the person didn't start, in the last
    /// day ([`asks::MAX_UNTYPED_ASKS`]).
    #[serde(default)]
    untyped_asks: BTreeMap<String, Vec<DateTime<Utc>>>,
}

impl Stored {
    /// `report` went out or was let go: it isn't told again. Whether there
    /// was something to note.
    fn handle(&mut self, report: &Report) -> bool {
        let Some(turn) = &report.turn else {
            return false;
        };
        if report.answer.is_some() {
            self.asks.retain(|ask| ask.key() != *turn);
        } else {
            self.handled.insert(report.child.clone(), turn.clone());
        }
        true
    }
}

#[derive(Debug, Clone)]
struct Baseline {
    indicator: Indicator,
}

/// What a parent is doing when its reports are due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentState {
    /// Gone or archived: its reports are dropped.
    Gone,
    Busy,
    Idle,
    /// A bug the person paused (H11): its reports are held for it
    /// (`crate::hive_pause`), whatever it is doing.
    Paused,
}

/// The decisions, without the engine: tests drive it directly.
struct Tracker {
    started_at: DateTime<Utc>,
    baselines: HashMap<String, Baseline>,
    stored: Stored,
    pending: Vec<Report>,
    delivered: HashMap<String, VecDeque<Instant>>,
}

impl Tracker {
    fn new(stored: Stored, started_at: DateTime<Utc>) -> Self {
        Self {
            started_at,
            baselines: HashMap::new(),
            stored,
            pending: Vec::new(),
            delivered: HashMap::new(),
        }
    }

    /// Note every child's state; queue the reports it calls for. `drove`
    /// names who hears the child's latest turn: the parent that drove it,
    /// or another lead of its bug that did ([`report_to`]); `None` when
    /// nobody does. Returns whether the stored state changed.
    fn observe(
        &mut self,
        sessions: &[Session],
        chats: &[Chat],
        device_id: &str,
        now: DateTime<Utc>,
        at: Instant,
        drove: &dyn Fn(&Chat) -> Option<String>,
    ) -> bool {
        let mut changed = false;
        let by_id = index(chats);
        for session in sessions {
            let Some(child) = by_id.get(session.chat_id.as_str()).copied() else {
                continue;
            };
            let Some(parent_id) = child.parent_chat_id.as_deref() else {
                continue;
            };
            let indicator = effective_indicator(Some(session), now);
            let prev = self
                .baselines
                .insert(child.id.clone(), Baseline { indicator });
            // The parent's device reports, so its waits can mark results seen.
            if !by_id
                .get(parent_id)
                .is_some_and(|c| c.device_id == device_id)
            {
                continue;
            }
            let turn = completion(session);
            let handled = self.stored.handled.get(&child.id).cloned();
            // A child from before this engine started, never reported: take
            // its state as it is, so an upgrade doesn't report old turns.
            let new_child = child.created_at >= self.started_at;
            if prev.is_none()
                && handled.is_none()
                && !new_child
                && let Some(turn) = &turn
            {
                self.stored.handled.insert(child.id.clone(), turn.clone());
                changed = true;
                continue;
            }
            let entered = |state: Indicator| {
                indicator == state
                    && prev
                        .as_ref()
                        .map_or(new_child, |prev| prev.indicator != state)
            };
            let kind = if entered(Indicator::Errored) {
                Some(ReportKind::Failed)
            } else if entered(Indicator::AwaitingInput) {
                Some(ReportKind::NeedsInput)
            } else if turn.is_some() && turn != handled {
                Some(ReportKind::Finished)
            } else {
                None
            };
            if prev.as_ref().is_none_or(|p| p.indicator != indicator) {
                tracing::debug!(
                    child = %child.id, ?indicator, ?turn, ?handled, first = prev.is_none(), new_child, ?kind,
                    outcome = ?session.last_turn_outcome.as_ref().map(|o| (o.status, o.finished_at)),
                    "side chat state"
                );
            }
            let Some(kind) = kind else { continue };
            let report_turn = (kind == ReportKind::Finished)
                .then(|| turn.clone())
                .flatten();
            let queued = self
                .pending
                .iter()
                .any(|r| r.child == child.id && r.kind == kind && r.turn == report_turn);
            if queued {
                continue;
            }
            let to = (!child.archived && !self.stored.opted_out.contains(&child.id))
                .then(|| drove(child))
                .flatten();
            tracing::debug!(child = %child.id, ?kind, ?to, "side chat report");
            let Some(to) = to else {
                // Let it go for good: it isn't asked about again.
                if let Some(turn) = report_turn {
                    self.stored.handled.insert(child.id.clone(), turn);
                    changed = true;
                }
                continue;
            };
            self.pending.push(Report {
                child: child.id.clone(),
                parent: to,
                kind,
                turn: report_turn,
                rejected: None,
                answer: None,
                at,
            });
        }
        changed
    }

    /// Queue a `Failed` report for each child Run that the host rejected
    /// before its turn started, unless it was reported or seen already.
    /// `starts` holds only children the parent drove that have no session
    /// row and were created after this engine started. Nothing is stored
    /// here: a report counts as handled once it goes out or a wait saw it.
    fn observe_rejected(&mut self, starts: Vec<RejectedStart>, at: Instant) {
        for start in starts {
            let handled = self.stored.handled.get(&start.child) == Some(&start.key);
            let queued = self
                .pending
                .iter()
                .any(|r| r.child == start.child && r.turn.as_ref() == Some(&start.key));
            if handled || queued || self.stored.opted_out.contains(&start.child) {
                continue;
            }
            tracing::debug!(child = %start.child, reason = %start.reason, "side chat report: run rejected");
            self.pending.push(Report {
                child: start.child,
                parent: start.parent,
                kind: ReportKind::Failed,
                turn: Some(start.key),
                rejected: Some(start.reason),
                answer: None,
                at,
            });
        }
    }

    /// Queue the answer to each question that has one.
    fn observe_answers(&mut self, answers: Vec<(Ask, AskEnd)>, at: Instant) {
        for (ask, end) in answers {
            self.pending.push(Report {
                turn: Some(ask.key()),
                child: ask.bug,
                parent: ask.asker,
                kind: ReportKind::Finished,
                rejected: None,
                answer: Some(end),
                at,
            });
        }
    }

    /// When the loop must look again if no watch fires first: within
    /// [`TICK`] while reports wait, within [`START_POLL`] while a new child
    /// without a session row may still have its first Run rejected
    /// (`watching_starts`), and otherwise when a child's live row goes stale,
    /// as its indicator then changes with the clock alone (a question that
    /// goes stale and comes back is asked again). Past all of those, the
    /// [`IDLE_FALLBACK`].
    fn next_wake(
        &self,
        sessions: &[Session],
        chats: &HashMap<&str, &Chat>,
        watching_starts: bool,
        now: DateTime<Utc>,
        at: Instant,
    ) -> Instant {
        if !self.pending.is_empty() {
            return at + TICK;
        }
        let mut wake = at + IDLE_FALLBACK;
        if watching_starts {
            wake = wake.min(at + START_POLL);
        }
        let stale = sessions
            .iter()
            .filter(|s| {
                chats
                    .get(s.chat_id.as_str())
                    .is_some_and(|c| c.parent_chat_id.is_some())
            })
            .filter(|s| {
                matches!(
                    effective_indicator(Some(s), now),
                    Indicator::Working | Indicator::AwaitingInput
                )
            })
            // `age > SESSION_STALE_MS` first holds one millisecond past it.
            .map(|s| s.updated_at + chrono::TimeDelta::milliseconds(SESSION_STALE_MS + 1))
            .min();
        if let Some(deadline) = stale {
            let wait = (deadline - now).to_std().unwrap_or_default().max(TICK);
            wake = wake.min(at + wait);
        }
        wake
    }

    /// A wait showed the parent this child's state: nothing pending for it
    /// is news any more.
    fn seen(&mut self, child: &str, turn: Option<String>) -> bool {
        self.pending.retain(|r| r.child != child || r.answer.is_some());
        match turn {
            Some(turn) if self.stored.handled.get(child) != Some(&turn) => {
                self.stored.handled.insert(child.to_owned(), turn);
                true
            }
            _ => false,
        }
    }

    fn set_report(&mut self, child: &str, report: bool) -> bool {
        if report {
            self.stored.opted_out.remove(child)
        } else {
            self.pending.retain(|r| r.child != child || r.answer.is_some());
            self.stored.opted_out.insert(child.to_owned())
        }
    }

    /// Take the reports to send now, grouped by parent, each saying whether
    /// its parent is a paused bug (held, not sent; they don't count against
    /// [`RATE_MAX`], as holding wakes nobody). Dropped reports (parent gone,
    /// setting off, too many) count as handled. The setting is about side
    /// chats: an answer to a bug's own question goes with it off. Returns
    /// the deliveries and whether the stored state changed.
    fn due(
        &mut self,
        at: Instant,
        enabled: bool,
        parent: &dyn Fn(&str) -> ParentState,
    ) -> (Vec<(String, Vec<Report>, bool)>, bool) {
        let mut deliveries = Vec::new();
        let mut changed = false;
        if !enabled {
            let (keep, dropped): (Vec<_>, Vec<_>) = self
                .pending
                .drain(..)
                .partition(|report| report.answer.is_some());
            self.pending = keep;
            for report in &dropped {
                changed |= self.stored.handle(report);
            }
        }
        let mut parents: Vec<String> = self.pending.iter().map(|r| r.parent.clone()).collect();
        parents.sort();
        parents.dedup();
        for id in parents {
            let state = parent(&id);
            let newest = self
                .pending
                .iter()
                .filter(|r| r.parent == id)
                .map(|r| r.at)
                .max();
            let ready = match state {
                ParentState::Busy => false,
                ParentState::Gone => true,
                ParentState::Idle | ParentState::Paused => {
                    newest.is_some_and(|n| at.duration_since(n) >= COALESCE)
                }
            };
            if !ready {
                continue;
            }
            let recent = self.delivered.entry(id.clone()).or_default();
            while recent
                .front()
                .is_some_and(|t| at.duration_since(*t) > RATE_WINDOW)
            {
                recent.pop_front();
            }
            let full = state == ParentState::Idle && recent.len() >= RATE_MAX;
            // Past the limit an answer waits its time: its asker ended its
            // turn to hear it.
            let (group, rest): (Vec<_>, Vec<_>) = self
                .pending
                .drain(..)
                .partition(|r| r.parent == id && !(full && r.answer.is_some()));
            self.pending = rest;
            if group.is_empty() {
                continue;
            }
            for report in &group {
                changed |= self.stored.handle(report);
            }
            if state == ParentState::Gone {
                continue;
            }
            if state == ParentState::Paused {
                deliveries.push((id, group, true));
                continue;
            }
            if full {
                tracing::warn!(parent = %id, dropped = group.len(), "side chat reports held back: too many in ten minutes");
                continue;
            }
            self.delivered.entry(id.clone()).or_default().push_back(at);
            deliveries.push((id, group, false));
        }
        (deliveries, changed)
    }
}

#[derive(Clone)]
pub struct ParentWake {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    doc_host: DocHost,
    device_id: String,
    sessions: watch::Receiver<Vec<Session>>,
    store_path: PathBuf,
    settings_path: PathBuf,
    /// [`SETTING`] as last read, keyed by the file's modification time and
    /// length, so a step doesn't parse `ui-settings.json` again.
    setting: Mutex<Option<(Option<SystemTime>, u64, bool)>>,
    tracker: Mutex<Tracker>,
    shutdown: CancellationToken,
    /// A bug asked another one: look at once (H22).
    asked: tokio::sync::Notify,
    /// What waits for paused bugs (H11).
    held: Arc<crate::hive_pause::HeldStore>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ParentWake {
    /// `sessions` is the merged watch, so children on other devices count.
    pub fn start(
        workspace: WorkspaceHost,
        doc_host: DocHost,
        sessions: watch::Receiver<Vec<Session>>,
        device_id: &str,
        store_root: &Path,
        data_dir: &Path,
    ) -> Self {
        let store_path = store_root.join(STORE_FILE);
        let stored = std::fs::read(&store_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let service = Self {
            inner: Arc::new(Inner {
                workspace,
                doc_host,
                device_id: device_id.to_owned(),
                sessions: sessions.clone(),
                store_path,
                settings_path: data_dir.join("ui-settings.json"),
                setting: Mutex::new(None),
                tracker: Mutex::new(Tracker::new(stored, Utc::now())),
                shutdown: CancellationToken::new(),
                asked: tokio::sync::Notify::new(),
                held: crate::hive_pause::HeldStore::at(store_root),
            }),
        };
        // A held boot's reports go once it is released: look again then.
        let hold = service.inner.workspace.boot_hold();
        if hold.held() {
            let inner = service.inner.clone();
            hold.when_released(move || inner.asked.notify_one());
        }
        tokio::spawn(service.clone().run(sessions));
        service
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// The app's `ui-settings.json` on this device.
    pub fn settings_path(&self) -> &Path {
        &self.inner.settings_path
    }

    /// The parent's wait returned this child's state (MCP `ParentWake seen`).
    /// `by` is the chat whose wait it was (H13: any lead of the child's bug
    /// may wait on it): a wait of one lead doesn't take a report another
    /// lead is owed. Without `by` (an older server), as before.
    pub fn seen(&self, child: &str, turn: Option<String>, by: Option<&str>) {
        if let Some(by) = by
            && let Some(chat) = self.inner.workspace.chat(child).ok().flatten()
            && let Some(to) = self.reported_to(&chat)
            && to != by
        {
            return;
        }
        let changed = lock(&self.inner.tracker).seen(child, turn);
        if changed {
            self.save();
        }
    }

    /// Whether `chat_id` is about to hear from a side chat.
    pub fn owes(&self, chat_id: &str) -> bool {
        lock(&self.inner.tracker)
            .pending
            .iter()
            .any(|report| report.parent == chat_id)
    }

    /// `create_chat { report }`: whether this child reports back.
    pub fn set_report(&self, child: &str, report: bool) {
        let changed = lock(&self.inner.tracker).set_report(child, report);
        if changed {
            self.save();
        }
    }

    /// Whether it was written.
    fn save(&self) -> bool {
        let stored = lock(&self.inner.tracker).stored.clone();
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.inner.store_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.inner.store_path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&stored)?)?;
            std::fs::rename(&tmp, &self.inner.store_path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving side chat reports failed");
            return false;
        }
        true
    }

    /// [`SETTING`], read again only when the file changed.
    fn enabled(&self) -> bool {
        let stamp = std::fs::metadata(&self.inner.settings_path)
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()));
        let mut cached = lock(&self.inner.setting);
        if let (Some((modified, len)), Some((was_modified, was_len, value))) = (stamp, *cached)
            && modified.is_some()
            && modified == was_modified
            && len == was_len
        {
            return value;
        }
        let value = read_setting(&self.inner.settings_path);
        *cached = stamp.map(|(modified, len)| (modified, len, value));
        value
    }

    async fn run(self, mut sessions: watch::Receiver<Vec<Session>>) {
        let mut chats = self.inner.workspace.watch_chats();
        // A first look straight away, as the interval this replaced did.
        let mut wake = Instant::now();
        loop {
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                changed = sessions.changed() => if changed.is_err() { return },
                changed = chats.changed() => if changed.is_err() { return },
                () = self.inner.asked.notified() => {}
                () = tokio::time::sleep_until(wake) => {}
            }
            let sessions = sessions.borrow_and_update().clone();
            let chats = chats.borrow_and_update().clone();
            wake = self.step(&sessions, &chats);
        }
    }

    /// One look at every child; returns when to look again with no change.
    fn step(&self, sessions: &[Session], chats: &[Chat]) -> Instant {
        let at = Instant::now();
        let now = Utc::now();
        let drove = |child: &Chat| self.reported_to(child);
        let by_id = index(chats);
        let with_row: HashSet<&str> = sessions.iter().map(|s| s.chat_id.as_str()).collect();
        // Read only when a report is due. A paused bug's other
        // conversations wait with it (H13): what they hear is held for the
        // bug's one resume message.
        let paused_leads = std::cell::OnceCell::new();
        let paused_leads = || {
            paused_leads.get_or_init(|| crate::hive_threads::paused_leads(&self.inner.workspace))
        };
        let paused = std::cell::OnceCell::new();
        let paused =
            || paused.get_or_init(|| paused_leads().keys().cloned().collect::<HashSet<String>>());
        let held_for = |id: &str| {
            paused_leads()
                .get(id)
                .cloned()
                .unwrap_or_else(|| id.to_owned())
        };
        let session_of = |id: &str| sessions.iter().find(|s| s.chat_id == id);
        // A held boot (`boot_hold`) wakes no parent nobody spoke to since:
        // its reports wait, as for one that is busy.
        let hold = self.inner.workspace.boot_hold();
        let parent = |id: &str| {
            if hold.holds(id) {
                return ParentState::Busy;
            }
            parent_state(by_id.get(id).copied(), session_of(id), now, paused())
        };
        let started_at = lock(&self.inner.tracker).started_at;
        let starts: Vec<&Chat> = chats
            .iter()
            .filter(|child| {
                !child.archived
                    && child.created_at >= started_at
                    && !with_row.contains(child.id.as_str())
            })
            .filter(|child| {
                child.parent_chat_id.as_deref().is_some_and(|parent| {
                    by_id
                        .get(parent)
                        .is_some_and(|c| c.device_id == self.inner.device_id)
                })
            })
            .collect();
        let watching_starts = !starts.is_empty();
        let rejected: Vec<RejectedStart> = starts
            .into_iter()
            .filter_map(|child| self.rejected_start(child))
            .collect();
        let (answers, asks_changed, asks_open) = self.look_at_asks(sessions, &by_id, now);
        let (deliveries, changed, wake) = {
            let mut tracker = lock(&self.inner.tracker);
            tracker.observe_answers(answers, at);
            let observed = tracker.observe(sessions, chats, &self.inner.device_id, now, at, &drove);
            tracker.observe_rejected(rejected, at);
            // The setting only matters to reports that are due.
            let enabled = tracker.pending.is_empty() || self.enabled();
            let (deliveries, due_changed) = tracker.due(at, enabled, &parent);
            let mut wake = tracker.next_wake(sessions, &by_id, watching_starts, now, at);
            if asks_open {
                wake = wake.min(at + asks::ASK_POLL);
            }
            (deliveries, observed || due_changed || asks_changed, wake)
        };
        // A paused bug's reports are held before their turns are saved as
        // handled: a restart in between finds them again, and the held
        // store knows them by key (H11).
        let (held, deliveries): (Vec<_>, Vec<_>) =
            deliveries.into_iter().partition(|(_, _, paused)| *paused);
        let held: Vec<(String, Vec<String>)> = held
            .into_iter()
            .map(|(parent, reports, _)| {
                let bug = held_for(&parent);
                let keys = self.hold(&bug, &parent, &reports, chats);
                (bug, keys)
            })
            .collect();
        if changed && self.save() {
            for (parent, keys) in held {
                self.inner.held.settled(&parent, &keys);
            }
        }
        for (parent, reports, _) in deliveries {
            if let Err(error) = self.deliver(&parent, &reports, chats) {
                tracing::warn!(parent = %parent, %error, "delivering side chat reports failed");
            }
        }
        wake
    }

    /// Keep a paused bug's reports for its resume (`crate::hive_pause`): the
    /// same blocks a report has, saved to `reports/` as they would be.
    /// Returns the held keys, let go once the turns are saved as handled.
    /// `bug_id` is whose resume message they join: the parent's own, or for
    /// one of a bug's other conversations the bug's (H13).
    fn hold(
        &self,
        bug_id: &str,
        parent_id: &str,
        reports: &[Report],
        chats: &[Chat],
    ) -> Vec<String> {
        let blocks = self.blocks(parent_id, reports, chats);
        let mut held = 0;
        let mut keys = Vec::new();
        for (report, block) in reports.iter().zip(blocks) {
            let key = held_key(report);
            if self.inner.held.hold(
                bug_id,
                crate::hive_pause::HeldKind::Report,
                block,
                key.clone(),
            ) {
                held += 1;
            }
            keys.extend(key);
        }
        tracing::info!(parent = %parent_id, reports = held, "held side chat reports for a paused bug");
        keys
    }

    /// Who hears the end of the child's latest turn ([`report_to`] of the
    /// agent that sent its latest prompt).
    fn reported_to(&self, child: &Chat) -> Option<String> {
        let commands = self
            .inner
            .doc_host
            .open(&child.id)
            .ok()?
            .doc()
            .read_commands()
            .ok()?;
        report_to(&self.inner.workspace, child, driver(&commands))
    }

    /// The child's latest Run or Steer, when its parent sent it and the host
    /// rejected it (or it expired undelivered). Only asked about children
    /// with no session row: one that has run reports through its row.
    fn rejected_start(&self, child: &Chat) -> Option<RejectedStart> {
        let commands = self
            .inner
            .doc_host
            .open(&child.id)
            .ok()?
            .doc()
            .read_commands()
            .ok()?;
        let latest = commands
            .iter()
            .filter(|c| {
                matches!(
                    c.payload,
                    SessionCommandPayload::Run { .. } | SessionCommandPayload::Steer { .. }
                )
            })
            .max_by_key(|c| c.issued_at)?;
        // Its parent sent it, or (H13) another lead of its bug.
        let to = report_to(
            &self.inner.workspace,
            child,
            latest
                .agent
                .as_ref()
                .and_then(|agent| agent.chat_id.as_deref()),
        )?;
        let reason = match latest.status {
            SessionCommandStatus::Rejected => latest
                .resolution
                .clone()
                .unwrap_or_else(|| "no reason given".into()),
            SessionCommandStatus::Expired => "it expired before its device ran it".into(),
            _ => return None,
        };
        Some(RejectedStart {
            child: child.id.clone(),
            parent: to,
            key: rejected_key(&latest.id),
            reason,
        })
    }

    /// What the report says the child did: its current result (O5), or
    /// for a finished turn its last reply.
    fn child_news(&self, child: &str, kind: ReportKind) -> Option<String> {
        let entries = self
            .inner
            .doc_host
            .open(child)
            .ok()?
            .doc()
            .read_entries()
            .ok()?;
        news(&entries, kind)
    }

    fn deliver(&self, parent_id: &str, reports: &[Report], chats: &[Chat]) -> Result<(), String> {
        let parent = chats
            .iter()
            .find(|c| c.id == parent_id)
            .ok_or("the parent is gone")?;
        // A report held while its bug was paused goes with the resume
        // message, even when a restart found it again (H11), also one for
        // a conversation of the bug, held under the bug (H13).
        let held_by = crate::hive_threads::lead_of(&self.inner.workspace, parent_id)
            .map_or_else(|| parent_id.to_owned(), |lead| lead.bug_id);
        let reports: Vec<Report> = reports
            .iter()
            .filter(|report| {
                held_key(report).is_none_or(|key| !self.inner.held.taken(&held_by, &key))
            })
            .cloned()
            .collect();
        if reports.is_empty() {
            return Ok(());
        }
        let blocks = self.blocks(parent_id, &reports, chats);
        let mut text = if reports.iter().all(|report| report.answer.is_some()) {
            asks::answer_message(&blocks)
        } else {
            report_message(&blocks)
        };
        // O7: a parent that is itself a side chat still owes its own parent a
        // result. Claude defers MCP tools, so say it here, as the routing
        // header on its parent's messages does (O5).
        if parent.parent_chat_id.is_some() {
            text.push_str(SIDE_PARENT_TAIL);
        }
        self.queue_report(parent, parent_id, text)?;
        tracing::info!(parent = %parent_id, reports = reports.len(), "side chats reported back");
        Ok(())
    }

    /// A block for each report, as the parent reads it; what a report hands
    /// back is saved in a bug's `reports/` on the way.
    fn blocks(&self, parent_id: &str, reports: &[Report], chats: &[Chat]) -> Vec<String> {
        let parent = chats.iter().find(|c| c.id == parent_id);
        reports
            .iter()
            .map(|report| {
                let child = chats.iter().find(|c| c.id == report.child);
                let title = child.and_then(|c| c.title.clone());
                if let Some(end) = &report.answer {
                    return asks::answer_block(&report.child, title.as_deref(), end);
                }
                if let Some(reason) = &report.rejected {
                    return rejected_block(&report.child, title.as_deref(), reason);
                }
                let mut news = self.child_news(&report.child, report.kind);
                // O6: how to hand a finished worktree child's work back.
                if report.kind == ReportKind::Finished
                    && let Some(child) = child
                    && let Some(parent) = parent
                    && let Some(branch) = child
                        .branch
                        .as_deref()
                        .filter(|b| b.starts_with("halterio/"))
                {
                    // Mesh M5: on another computer the branch exists only there.
                    let hint = match remote_device_name(&self.inner.workspace, parent, child) {
                        Some(device) => halterio_proto::remote_worktree_hand_back(branch, &device),
                        None => halterio_proto::worktree_hand_back(branch),
                    };
                    news = Some(match news {
                        Some(news) => format!("{news}\n{hint}"),
                        None => hint,
                    });
                }
                // The Hive: a lead keeps what its crew hand back, in its
                // bug's home when it is one of the bug's conversations (H13).
                if let (Some(news), Some(data_dir)) =
                    (news.as_deref(), self.inner.settings_path.parent())
                    && let Some(home) =
                        crate::hive_threads::home_of(&self.inner.workspace, data_dir, parent_id)
                {
                    crate::hive::save_report_in(&home, &report.child, title.as_deref(), news);
                }
                report_block(
                    &report.child,
                    title.as_deref(),
                    report.kind,
                    news.as_deref(),
                )
            })
            .collect()
    }

    /// The folder `chat` works in: its own, else its project's.
    fn folder(&self, chat: &Chat) -> Option<String> {
        chat.cwd.clone().or_else(|| {
            chat.space_id
                .as_deref()
                .and_then(|s| self.inner.workspace.space(s).ok().flatten())
                .map(|s| s.path)
        })
    }

    /// A Run of `text` in `chat`, with its row's settings. On this computer
    /// held to what the host allows such a row (RC-3), as a queued message
    /// is; another computer checks it when it arrives there.
    fn run_request(&self, chat: &Chat, text: String) -> Result<RunRequest, String> {
        let config = chat.config.clone();
        let cwd = self.folder(chat).ok_or("the chat has no folder")?;
        let mut request = RunRequest {
            account: None,
            prompt: text,
            harness: config.as_ref().map(|c| c.harness),
            model: config.as_ref().and_then(|c| c.model.clone()),
            reasoning: config.as_ref().and_then(|c| c.reasoning),
            model_options: config
                .as_ref()
                .map(|c| c.model_options.clone())
                .unwrap_or_default(),
            cwd,
            sandbox: config
                .as_ref()
                .map(|c| c.sandbox)
                .unwrap_or(SandboxLevel::WorkspaceWrite),
            auto_approve: false,
            resume: None,
            attachments: Vec::new(),
            worktree: None,
            mcp: None,
            env: Default::default(),
        };
        if chat.device_id == self.inner.device_id {
            self.inner.doc_host.guard_row_request(
                &chat.id,
                chat.space_id.as_deref(),
                &mut request,
            )?;
        }
        Ok(request)
    }

    /// Start a turn in `parent` with `text`.
    fn queue_report(&self, parent: &Chat, parent_id: &str, text: String) -> Result<(), String> {
        let request = self.run_request(parent, text)?;
        self.inner
            .doc_host
            .queue_command(
                parent_id,
                SessionCommandPayload::Run {
                    request,
                    message_id: uuid::Uuid::new_v4().to_string(),
                },
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// What a held report is known by: its child and the turn it is about.
fn held_key(report: &Report) -> Option<String> {
    report
        .turn
        .as_ref()
        .map(|turn| format!("report\n{}\n{turn}", report.child))
}

/// The agent chat that sent the latest prompt (Run or Steer) in
/// `commands`, or `None` when a person did. A report this watcher sent
/// doesn't count (O7): with side chats of side chats, a middle chat woken by
/// its own side chat's report is still doing its parent's task, and its
/// parent should hear when that turn ends.
pub(crate) fn driver(commands: &[halterio_doc::SessionCommandEntry]) -> Option<&str> {
    commands
        .iter()
        .filter(|c| match &c.payload {
            SessionCommandPayload::Run { request, .. } => !is_report(&request.prompt),
            SessionCommandPayload::Steer { .. } => true,
            _ => false,
        })
        .max_by_key(|c| c.issued_at)
        .and_then(|c| c.agent.as_ref())
        .and_then(|agent| agent.chat_id.as_deref())
}

/// Who hears the end of the turn `driver` started in `child`: its parent
/// when the parent sent it; and since a bug's crew is the union of its
/// conversations' crews (H13), any lead of the bug whose crew `child` is
/// (the bug's own session or one of its live conversations) that sent it.
/// The one that asked gets the answer; the child's parent stays as it is.
/// `None` for a person's prompt, or one from anyone else.
pub(crate) fn report_to(
    workspace: &WorkspaceHost,
    child: &Chat,
    driver: Option<&str>,
) -> Option<String> {
    let driver = driver?;
    let parent = child.parent_chat_id.as_deref()?;
    if driver == parent {
        return Some(parent.to_owned());
    }
    let bug = crate::hive_threads::lead_of(workspace, parent)?.bug_id;
    let driver_bug = crate::hive_threads::lead_of(workspace, driver)?.bug_id;
    (driver_bug == bug).then(|| driver.to_owned())
}

/// The end of a report to a parent that is itself a side chat.
const SIDE_PARENT_TAIL: &str = "\n\nYou are a side chat too: when the task your own parent gave you is done, call the Halterio `report_result` tool before your final reply, as its message asked.";

const REPORT_HEADER: &str = "[Report from a Halterio side chat you started. Nobody typed this.]";
const REPORTS_HEADER_TAIL: &str = " Halterio side chats you started. Nobody typed this.]";

/// Whether `prompt` is a report this watcher sent ([`report_message`]), or
/// another bug's answer to a question ([`asks::answer_message`]).
pub fn is_report(prompt: &str) -> bool {
    let first = prompt.lines().next().unwrap_or_default();
    first == REPORT_HEADER
        || halterio_proto::hive::is_answer(prompt)
        || first
            .strip_prefix("[Reports from ")
            .and_then(|rest| rest.strip_suffix(REPORTS_HEADER_TAIL))
            .is_some_and(|n| n.parse::<usize>().is_ok())
}

/// What a report says when the child's run was refused for its access
/// level (DAN-118): the level is the person's call, so the parent leaves it
/// to them instead of starting the work again at another one.
const LEVEL_REFUSED_TAIL: &str = "Its agent can’t hold the access level you gave it on this \
computer. Don’t start it again at another level yourself: the person picks one on that chat’s \
error card, and you hear back when it runs. Tell them it’s waiting on that. Until then, start no \
more chats at that level on this computer; do the reading yourself if it can’t wait.";

/// The level refusal that ended `entries`' last turn, if one did.
fn level_refusal(entries: &[halterio_doc::SessionMessageEntry]) -> Option<&str> {
    use halterio_proto::run_errors::{LevelProblem, level_problem};
    let user = entries.iter().rposition(|e| e.role == MessageRole::User)?;
    entries[user + 1..]
        .iter()
        .flat_map(|entry| &entry.parts)
        .find_map(|part| match part {
            MessagePart::Error { message, .. }
                if level_problem(message) == Some(LevelProblem::Refused) =>
            {
                Some(message.as_str())
            }
            _ => None,
        })
}

/// [`ParentWake::child_news`] from the child's transcript.
fn news(entries: &[halterio_doc::SessionMessageEntry], kind: ReportKind) -> Option<String> {
    if kind == ReportKind::Failed
        && let Some(refusal) = level_refusal(entries)
    {
        return Some(format!("Error: {refusal}\n{LEVEL_REFUSED_TAIL}"));
    }
    if let Some(result) = halterio_doc::current_result(entries) {
        return Some(result_text(&result));
    }
    (kind == ReportKind::Finished)
        .then(|| last_reply(entries))
        .flatten()
        .map(|reply| format!("Its last reply:\n{reply}"))
}

fn last_reply(entries: &[halterio_doc::SessionMessageEntry]) -> Option<String> {
    let entry = entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)?;
    let text: String = entry
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| truncate(text, REPLY_LIMIT))
}

/// The name of the computer `child` runs on when it isn't `parent`'s (its id
/// when the registry doesn't name it). A Cloud chat keeps the general text:
/// `remove_worktree` doesn't reach it.
fn remote_device_name(workspace: &WorkspaceHost, parent: &Chat, child: &Chat) -> Option<String> {
    if child.device_id == parent.device_id
        || child
            .device_id
            .starts_with(halterio_proto::CLOUD_DEVICE_PREFIX)
    {
        return None;
    }
    let name = workspace
        .read_devices()
        .ok()
        .and_then(|devices| devices.into_iter().find(|d| d.id == child.device_id))
        .map(|device| device.name)
        .filter(|name| !name.trim().is_empty());
    Some(name.unwrap_or_else(|| child.device_id.clone()))
}

/// `paused` names the bugs the person paused (H11).
/// Chats by id, built once per step.
fn index(chats: &[Chat]) -> HashMap<&str, &Chat> {
    chats.iter().map(|c| (c.id.as_str(), c)).collect()
}

/// [`SETTING`] from `ui-settings.json`; absent or unreadable means on.
fn read_setting(path: &Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value.get(SETTING).and_then(serde_json::Value::as_bool))
        .unwrap_or(true)
}

fn parent_state(
    parent: Option<&Chat>,
    session: Option<&Session>,
    now: DateTime<Utc>,
    paused: &HashSet<String>,
) -> ParentState {
    let Some(parent) = parent else {
        return ParentState::Gone;
    };
    if parent.archived {
        return ParentState::Gone;
    }
    if paused.contains(&parent.id) {
        return ParentState::Paused;
    }
    match effective_indicator(session, now) {
        Indicator::Working | Indicator::AwaitingInput => ParentState::Busy,
        _ => ParentState::Idle,
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let cut: String = text.chars().take(limit).collect();
    format!("{cut}…")
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn report_block(child: &str, title: Option<&str>, kind: ReportKind, news: Option<&str>) -> String {
    let name = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => format!("\"{title}\" ({})", short(child)),
        None => short(child).to_owned(),
    };
    let what = match kind {
        ReportKind::Finished => "finished its turn",
        ReportKind::NeedsInput => {
            "is waiting for an answer (get_chat shows the question; answer with respond_to_input)"
        }
        ReportKind::Failed => "stopped with an error (read_chat shows it)",
    };
    let mut block = format!("Side chat {name}, chat {child}, {what}.");
    if let Some(news) = news {
        block.push('\n');
        block.push_str(news);
    }
    block
}

/// A child whose Run never started a turn, as the parent reads it.
fn rejected_block(child: &str, title: Option<&str>, reason: &str) -> String {
    let name = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => format!("\"{title}\" ({})", short(child)),
        None => short(child).to_owned(),
    };
    format!(
        "Side chat {name}, chat {child}, never started: its device rejected the message you sent it.\nReason: {}\nsend_message to it tries again; or archive_chat it and start another.",
        truncate(reason, REPLY_LIMIT)
    )
}

/// A reported result as the parent reads it in a report.
fn result_text(result: &halterio_doc::FoundResult<'_>) -> String {
    let mut text = format!("Its result: {}\n{}", result.status.as_str(), result.summary);
    let artifacts = result.artifacts;
    if let Some(branch) = &artifacts.branch {
        text.push_str(&format!("\nBranch: {branch}"));
    }
    if let Some(url) = &artifacts.pr_url {
        text.push_str(&format!("\nPull request: {url}"));
    }
    if !artifacts.files.is_empty() {
        const SHOWN: usize = 20;
        let mut files = artifacts
            .files
            .iter()
            .take(SHOWN)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if artifacts.files.len() > SHOWN {
            files.push_str(&format!(" and {} more", artifacts.files.len() - SHOWN));
        }
        text.push_str(&format!("\nFiles: {files}"));
    }
    if let Some(notes) = &artifacts.notes {
        text.push_str(&format!("\nNotes: {}", truncate(notes, REPLY_LIMIT)));
    }
    text
}

fn report_message(blocks: &[String]) -> String {
    let header = if blocks.len() == 1 {
        REPORT_HEADER.to_owned()
    } else {
        format!("[Reports from {}{REPORTS_HEADER_TAIL}", blocks.len())
    };
    format!(
        "{header}\n\n{}\n\nUse read_chat or get_chat for details, send_message to continue a side chat, or wait_for_chats for the others. If there's nothing to do, reply briefly.",
        blocks.join("\n\n")
    )
}

#[cfg(test)]
#[path = "parent_wake_tests.rs"]
mod tests;
