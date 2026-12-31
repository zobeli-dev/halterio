//! Picks a turn back up after a plan limit stopped it
//! (docs/design/quality-of-life.md, Q8).
//!
//! The run loop reports every turn's end to the [`Book`], which keeps one
//! entry per chat with a stopped turn. The session's host owns that entry: it
//! lives in a file in this device's data dir, survives a restart, and reaches
//! everyone else as [`NativeTurnOutcome::limit`] on the session's row
//! (`crate::sessions::limit_wait`). [`LimitResume`] walks the
//! entries on a wall clock, because a monotonic timer stops while a laptop
//! sleeps, and sends what is due.
//!
//! [`NativeTurnOutcome::limit`]: halterio_proto::NativeTurnOutcome

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use halterio_proto::limit_resume::{
    LimitResumeAction, LimitWait, LimitWaitState, MAX_RESUMES, believable_reset,
};
use halterio_proto::run_errors::{ProviderProblem, is_crash_report, provider_problem};
use halterio_proto::{DoneStatus, HarnessId, SidebarPreferencesState};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::EngineError;
use crate::sessions::{Resend, SessionsEngine};
use crate::workspace_host::WorkspaceHost;

const FILE: &str = "limit-resumes.json";
/// How often the wall clock is read. Resumes are minutes-grained at best.
const TICK: Duration = Duration::from_secs(15);
/// A resume goes out this long after the reset, not on it: the clocks here and
/// at the provider differ, and a resend it refuses costs one of the
/// [`MAX_RESUMES`].
const RESET_MARGIN: chrono::Duration = chrono::Duration::seconds(30);
/// Past this, a resume that was due stops being what the person expects to
/// find happening. The same window as reviving a cut-off turn.
const OVERDUE_AFTER: chrono::Duration = chrono::Duration::hours(12);
/// Ticks this far apart mean the machine slept.
const SLEEP_GAP: chrono::Duration = chrono::Duration::seconds(90);
/// What a machine that just woke or booted gets to bring its network back.
const WAKE_GRACE: chrono::Duration = chrono::Duration::seconds(30);
/// A resend with no run this long after it was sent never started, whatever
/// way it failed. Longer than a start's retries.
const STUCK_AFTER: chrono::Duration = chrono::Duration::minutes(2);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The limit a turn hit. `resets_at` is the provider's word on when it lifts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LimitStop {
    pub resets_at: Option<DateTime<Utc>>,
    /// Only the error's words said so, not the harness. They were written for
    /// a chip, so a wrong match has to stay cheap (see [`Book::holds_queue`]).
    pub from_text: bool,
}

/// How a turn ended, for the book.
#[derive(Debug, Default)]
pub struct TurnEnd {
    /// What the person sent for it, when it can be sent again.
    pub message_id: Option<String>,
    /// The images that message went with.
    pub attachments: Vec<String>,
    pub stop: Option<LimitStop>,
}

/// Whether a turn that just ended stopped on a plan limit. Only a turn nobody
/// stopped: a Stop racing the limit is a Stop.
///
/// A harness's own signal counts on its own, since some failed turns end
/// `Completed` (Claude's assistant-level errors). Text is only believed from a
/// turn that failed, and only as its last error: "usage limit" in a passing
/// notice (Codex's image generation quota) ends nothing, and a crash report's
/// stderr tail can say anything.
pub fn limit_stop(
    status: DoneStatus,
    signal: Option<LimitStop>,
    last_error: Option<&str>,
    stopped_by_person: bool,
) -> Option<LimitStop> {
    if stopped_by_person || status == DoneStatus::Interrupted {
        return None;
    }
    let limit_words = || {
        last_error
            .filter(|error| !is_crash_report(error))
            .and_then(provider_problem)
            == Some(ProviderProblem::LimitReached)
    };
    signal.or_else(|| {
        (status == DoneStatus::Errored && limit_words()).then_some(LimitStop {
            resets_at: None,
            from_text: true,
        })
    })
}

/// What a resumed run sends a provider session that already holds the turn:
/// `crate::sessions::revival_prompt`'s nudge, for a turn a limit cut off.
pub(crate) fn continuation_prompt(original: &str) -> String {
    format!(
        "Your previous turn stopped because a usage limit was reached. The limit has reset. \
         Continue where you left off. Anything you already completed, such as edits, commands \
         or commits, is done: check before repeating it. The request is below for reference; \
         if it is not in your history yet, handle it now.\n\n\
         <request>\n{original}\n</request>"
    )
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// The stopped turn's user message.
    message_id: String,
    harness: HarnessId,
    stopped_at: DateTime<Utc>,
    resets_at: Option<DateTime<Utc>>,
    state: LimitWaitState,
    /// Automatic resumes of this message so far.
    #[serde(default)]
    resumes: u32,
    /// The account's usage has been asked when this limit lifts.
    #[serde(default)]
    looked_up: bool,
    /// The images the message went with, for a resend of the request itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<String>,
    /// See [`LimitStop::from_text`].
    #[serde(default)]
    from_text: bool,
    /// When it was sent again; the turn's end decides what comes next. On
    /// disk for the count: a turn in flight when the engine dies is the boot's
    /// recovery to revive, and it may stop on a limit again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resuming_since: Option<DateTime<Utc>>,
    /// Which send holds this resend. Two can be alive: one so slow it was
    /// given up on, and the click that came after. Only the holder may start.
    #[serde(skip)]
    claim: Option<u64>,
    /// The resend's run exists, so stopping it is a Stop's job, not Cancel's.
    #[serde(skip)]
    started: bool,
    /// A new message took the chat, and its run doesn't exist yet.
    #[serde(skip)]
    taken: bool,
}

impl Entry {
    fn resuming(&self) -> bool {
        self.resuming_since.is_some()
    }

    /// No send holds this any more.
    fn release(&mut self) {
        self.resuming_since = None;
        self.claim = None;
        self.started = false;
    }

    fn wait(&self) -> Option<LimitWait> {
        (!self.resuming() && !self.taken).then_some(LimitWait {
            resets_at: self.resets_at,
            state: self.state,
        })
    }

    /// Read back from the file: a time out of range was never one to wait for,
    /// and a resend under way has its grace from this boot.
    fn restored(mut self, now: DateTime<Utc>) -> Self {
        if self.resuming() {
            self.resuming_since = Some(now);
        }
        if self
            .resets_at
            .is_some_and(|at| at > now && !believable_reset(at, now))
        {
            self.resets_at = None;
            if self.state == LimitWaitState::Waiting {
                self.state = LimitWaitState::NoResetTime;
            }
        }
        self
    }
}

/// What a claimed wait sends.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ClaimedResend {
    pub claim: u64,
    pub message_id: String,
    pub attachments: Vec<String>,
}

/// What a Stop found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndedWait {
    Nothing,
    /// A wait, or a resend with no run yet: nothing is left to stop.
    Wait,
    /// A resend whose run exists, whatever the status says so far.
    Started,
}

/// The waits this device owns, one per chat.
pub struct Book {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
    preferences: watch::Receiver<SidebarPreferencesState>,
    /// A stop to look up, or a change to walk now rather than on the tick.
    wake: Notify,
    last_claim: AtomicU64,
}

impl Book {
    pub fn open(
        data_dir: &Path,
        preferences: watch::Receiver<SidebarPreferencesState>,
    ) -> Arc<Self> {
        let path = data_dir.join(FILE);
        let entries: BTreeMap<String, Entry> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "unreadable limit resumes: starting empty");
                BTreeMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(%error, "limit resumes unavailable: starting empty");
                BTreeMap::new()
            }
        };
        let now = Utc::now();
        let entries = entries
            .into_iter()
            .map(|(chat, entry)| (chat, entry.restored(now)))
            .collect();
        Arc::new(Self {
            path,
            entries: Mutex::new(entries),
            preferences,
            wake: Notify::new(),
            last_claim: AtomicU64::new(0),
        })
    }

    fn save(&self, entries: &BTreeMap<String, Entry>) {
        let write = || -> std::io::Result<()> {
            let bytes = serde_json::to_vec_pretty(entries)?;
            let temp = self.path.with_extension("json.tmp");
            std::fs::write(&temp, bytes)?;
            std::fs::rename(temp, &self.path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving limit resumes failed");
        }
    }

    /// What `chat_id`'s row says, if anything.
    pub fn wait(&self, chat_id: &str) -> Option<LimitWait> {
        lock(&self.entries).get(chat_id).and_then(Entry::wait)
    }

    /// Queued messages stay queued while a turn waits ahead of them: sent into
    /// the limit they'd each fail, and they'd take the chat from the stopped
    /// turn. Cancelling or resuming lets them go, as does a new message's run
    /// once it exists. A limit only the error's words named holds them only
    /// with a time to wait for: if the words were wrong, nothing else is
    /// stopping those messages.
    pub fn holds_queue(&self, chat_id: &str) -> bool {
        lock(&self.entries).get(chat_id).is_some_and(|entry| {
            entry.taken
                || entry.resuming()
                || !entry.from_text
                || entry.state == LimitWaitState::Waiting
        })
    }

    /// Whether `chat_id`'s stopped turn is sent again without the person: at
    /// its reset time, or once the account says when that is.
    pub fn pending(&self, chat_id: &str) -> bool {
        lock(&self.entries).get(chat_id).is_some_and(|entry| {
            entry.taken
                || entry.resuming()
                || match entry.state {
                    LimitWaitState::Waiting => true,
                    LimitWaitState::NoResetTime => !entry.looked_up,
                    _ => false,
                }
        })
    }

    /// Whether this device still keeps an entry for `chat_id`, shown or not.
    fn keeps(&self, chat_id: &str) -> bool {
        lock(&self.entries).contains_key(chat_id)
    }

    fn chats(&self) -> Vec<String> {
        lock(&self.entries).keys().cloned().collect()
    }

    fn entry(&self, chat_id: &str) -> Option<Entry> {
        lock(&self.entries).get(chat_id).cloned()
    }

    /// Change `chat_id`'s entry, if it has one, and keep the file up with it.
    fn update(&self, chat_id: &str, change: impl FnOnce(&mut Entry)) {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get_mut(chat_id) {
            change(entry);
            self.save(&entries);
        }
    }

    /// A message is about to run. Anything but the stopped message itself
    /// takes the chat over, and the wait stops showing at once, but keeps
    /// holding the queue until [`Self::release_taken`]: the queue goes after
    /// this message, whose run doesn't exist yet. Returns whether it took one.
    pub fn take(&self, chat_id: &str, message_id: Option<&str>) -> bool {
        let mut entries = lock(&self.entries);
        match entries.get_mut(chat_id) {
            Some(entry) if !entry.taken && Some(entry.message_id.as_str()) != message_id => {
                entry.taken = true;
                true
            }
            _ => false,
        }
    }

    /// The message that took the chat is running, or isn't going to.
    pub fn release_taken(&self, chat_id: &str) {
        let mut entries = lock(&self.entries);
        if entries.get(chat_id).is_some_and(|entry| entry.taken) {
            entries.remove(chat_id);
            self.save(&entries);
        }
    }

    /// A turn ended. `stopped` says whether a person stopped it, and is asked
    /// under the book's lock: a Stop counts first and ends the wait after, so
    /// it either shows here or finds the wait this inserts.
    pub fn turn_ended(
        &self,
        chat_id: &str,
        harness: HarnessId,
        end: TurnEnd,
        stopped: impl FnOnce() -> bool,
        now: DateTime<Utc>,
    ) {
        let TurnEnd {
            message_id,
            attachments,
            stop,
        } = end;
        let mut entries = lock(&self.entries);
        let previous = entries.remove(chat_id);
        let changed = previous.is_some();
        // The count follows the message, however the turn came to run: Resume
        // now zeroes it, and nothing else may.
        let previous = previous.filter(|entry| Some(&entry.message_id) == message_id.as_ref());
        let resumes = previous.as_ref().map_or(0, |entry| entry.resumes);
        let attachments = match previous {
            Some(entry) if attachments.is_empty() => entry.attachments,
            _ => attachments,
        };
        let on = self.preferences.borrow().limit_resume.resumes(chat_id);
        let (Some(stop), Some(message_id), true) = (stop, message_id, on && !stopped()) else {
            if changed {
                self.save(&entries);
            }
            return;
        };
        // A time already past can't be waited for: the provider refused after
        // the reset it names, or the snapshot is old. One too far off is a
        // mistake, seconds read as milliseconds, not a limit.
        let resets_at = stop.resets_at.filter(|at| believable_reset(*at, now));
        let state = if resumes >= MAX_RESUMES {
            LimitWaitState::GaveUp
        } else if resets_at.is_some() {
            LimitWaitState::Waiting
        } else {
            LimitWaitState::NoResetTime
        };
        entries.insert(
            chat_id.to_owned(),
            Entry {
                message_id,
                harness,
                stopped_at: now,
                resets_at,
                state,
                resumes,
                looked_up: false,
                attachments,
                from_text: stop.from_text,
                resuming_since: None,
                claim: None,
                started: false,
                taken: false,
            },
        );
        self.save(&entries);
        drop(entries);
        self.wake.notify_one();
    }

    /// The person's Cancel. Returns whether it applied, which means no turn
    /// runs for this wait: a resend whose run exists is past it, and so is a
    /// wait a new message has taken.
    pub fn cancel(&self, chat_id: &str) -> bool {
        let mut entries = lock(&self.entries);
        if entries
            .get(chat_id)
            .is_none_or(|entry| entry.started || entry.taken)
        {
            return false;
        }
        entries.remove(chat_id);
        self.save(&entries);
        true
    }

    /// End `chat_id`'s wait whatever its state, short of a new message's hold
    /// on the queue, and say what it found.
    pub fn forget(&self, chat_id: &str) -> EndedWait {
        let mut entries = lock(&self.entries);
        let Some(entry) = entries.get(chat_id).filter(|entry| !entry.taken) else {
            return EndedWait::Nothing;
        };
        let ended = if entry.started {
            EndedWait::Started
        } else {
            EndedWait::Wait
        };
        entries.remove(chat_id);
        self.save(&entries);
        ended
    }

    /// [`Self::forget`], for one send only: by the time it comes back, the wait
    /// can have failed, or belong to a newer send or message.
    fn forget_claim(&self, chat_id: &str, claim: u64) {
        let same = lock(&self.entries)
            .get(chat_id)
            .is_some_and(|entry| entry.claim == Some(claim));
        if same {
            self.forget(chat_id);
        }
    }

    /// The last check before a resend's run exists, under the run lock: true
    /// when this send still holds the wait, and from here Cancel is too late.
    /// A Cancel, Stop or new message landing earlier ended the send.
    pub fn may_start(&self, chat_id: &str, claim: u64) -> bool {
        let mut entries = lock(&self.entries);
        match entries.get_mut(chat_id) {
            Some(entry) if entry.claim == Some(claim) && !entry.taken => {
                entry.started = true;
                true
            }
            _ => false,
        }
    }

    /// The engine is going down because its account signed out, which ends
    /// everything it was going to do on its own, like a Stop.
    pub fn forget_all(&self) {
        let mut entries = lock(&self.entries);
        entries.clear();
        self.save(&entries);
    }

    /// Take `chat_id`'s wait to send it. A person's click is a fresh start for
    /// the loop guard.
    pub(crate) fn begin_resume(
        &self,
        chat_id: &str,
        by_person: bool,
        now: DateTime<Utc>,
    ) -> Option<ClaimedResend> {
        let mut entries = lock(&self.entries);
        let entry = entries
            .get_mut(chat_id)
            .filter(|entry| !entry.resuming() && !entry.taken)?;
        let claim = self.last_claim.fetch_add(1, Ordering::Relaxed) + 1;
        entry.resuming_since = Some(now);
        entry.claim = Some(claim);
        entry.started = false;
        entry.resumes = if by_person { 0 } else { entry.resumes + 1 };
        let claimed = ClaimedResend {
            claim,
            message_id: entry.message_id.clone(),
            attachments: entry.attachments.clone(),
        };
        self.save(&entries);
        Some(claimed)
    }

    /// A claimed resend that didn't go out, and can later: the wait is as it
    /// was, this try uncounted.
    fn put_back(&self, chat_id: &str, claim: u64) {
        self.update(chat_id, |entry| {
            if entry.claim == Some(claim) {
                entry.release();
                entry.resumes = entry.resumes.saturating_sub(1);
            }
        });
    }

    /// The resend `claim` holds won't start. `None` is one restored from the
    /// file, which no send holds.
    pub(crate) fn fail(&self, chat_id: &str, claim: Option<u64>) {
        self.update(chat_id, |entry| {
            if entry.claim == claim {
                entry.release();
                entry.state = LimitWaitState::Failed;
            }
        });
    }
}

/// Reads when `harness`'s active account's exhausted windows reset.
pub type ResetLookup =
    Arc<dyn Fn(HarnessId) -> BoxFuture<'static, Option<DateTime<Utc>>> + Send + Sync>;

/// Whether the machine just woke or booted, from wall-clock ticks.
#[derive(Default)]
struct WakeWatch {
    last: Option<DateTime<Utc>>,
    held_until: Option<DateTime<Utc>>,
}

impl WakeWatch {
    /// Note a tick. Returns whether resumes wait for the network this time.
    fn hold(&mut self, now: DateTime<Utc>) -> bool {
        if self.last.is_none_or(|last| now - last > SLEEP_GAP) {
            self.held_until = Some(now + WAKE_GRACE);
        }
        self.last = Some(now);
        self.held_until.is_some_and(|until| now < until)
    }
}

/// Cancel or Resume now, on this device, which hosts the chat.
pub(crate) async fn act(
    sessions: &SessionsEngine,
    chat_id: &str,
    action: LimitResumeAction,
) -> Result<bool, EngineError> {
    let Some(book) = sessions.limit_book() else {
        return Ok(false);
    };
    match action {
        LimitResumeAction::Cancel => {
            let cancelled = book.cancel(chat_id);
            sessions.refresh_limit_wait(chat_id);
            Ok(cancelled)
        }
        LimitResumeAction::ResumeNow => resume(sessions, &book, chat_id, true, Utc::now()).await,
    }
}

async fn resume(
    sessions: &SessionsEngine,
    book: &Book,
    chat_id: &str,
    by_person: bool,
    now: DateTime<Utc>,
) -> Result<bool, EngineError> {
    let Some(claimed) = book.begin_resume(chat_id, by_person, now) else {
        return Ok(false);
    };
    sessions.refresh_limit_wait(chat_id);
    let sent = sessions.resume_stopped_turn(chat_id, &claimed).await;
    let outcome = match sent {
        Ok(Resend::Sent) => Ok(true),
        // The chat moved on, or stopped wanting this: nothing is stopped now.
        Ok(Resend::MovedOn) => {
            book.forget_claim(chat_id, claimed.claim);
            Ok(false)
        }
        // A quit or a Cloud sleep: the next boot, or lift, picks it up.
        Ok(Resend::NotNow) => {
            book.put_back(chat_id, claimed.claim);
            Ok(false)
        }
        Err(error) => {
            book.fail(chat_id, Some(claimed.claim));
            Err(error)
        }
    };
    sessions.refresh_limit_wait(chat_id);
    outcome
}

#[derive(Clone)]
pub struct LimitResume {
    book: Arc<Book>,
    sessions: SessionsEngine,
    workspace: WorkspaceHost,
    lookup: Arc<Mutex<ResetLookup>>,
    wake_watch: Arc<Mutex<WakeWatch>>,
    shutdown: CancellationToken,
}

impl LimitResume {
    /// Waits survive a restart: their rows are back before the first tick.
    pub fn start(
        book: Arc<Book>,
        sessions: SessionsEngine,
        workspace: WorkspaceHost,
        lookup: ResetLookup,
    ) -> Self {
        for chat_id in book.chats() {
            sessions.refresh_limit_wait(&chat_id);
        }
        let service = Self {
            book,
            sessions,
            workspace,
            lookup: Arc::new(Mutex::new(lookup)),
            wake_watch: Arc::default(),
            shutdown: CancellationToken::new(),
        };
        tokio::spawn(service.clone().run());
        service
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// The account signed out: see [`Book::forget_all`].
    pub fn forget_all(&self) {
        self.book.forget_all();
    }

    /// Cancel or Resume now, as the RPC does.
    pub async fn act(&self, chat_id: &str, action: LimitResumeAction) -> Result<bool, EngineError> {
        act(&self.sessions, chat_id, action).await
    }

    /// Whether this device still keeps a wait for `chat_id`, shown or not.
    #[doc(hidden)]
    pub fn keeps(&self, chat_id: &str) -> bool {
        self.book.keeps(chat_id)
    }

    /// Answer reset lookups without asking any account: a test's usage.
    #[doc(hidden)]
    pub fn set_reset_lookup(&self, lookup: ResetLookup) {
        *lock(&self.lookup) = lookup;
    }

    async fn run(self) {
        let mut preferences = self.workspace.watch_sidebar_preferences();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => return,
                _ = tick.tick() => {}
                () = self.book.wake.notified() => {}
                // Turning a switch off ends a wait at once.
                changed = preferences.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            let now = Utc::now();
            let hold = lock(&self.wake_watch).hold(now);
            self.review(now, hold).await;
        }
    }

    /// Walk the waits as of `now`: end the ones nobody wants, fill in reset
    /// times, send what is due unless `hold` says to wait for the network.
    /// Nothing goes out before the replica has heard the account, as for T4:
    /// a settle or a switch from another device could still be on its way.
    pub async fn review(&self, now: DateTime<Utc>, hold: bool) {
        let hold = hold || !self.workspace.in_sync();
        for chat_id in self.book.chats() {
            // Often many at once: they share a reset time.
            if self.shutdown.is_cancelled() {
                return;
            }
            // A held boot (`boot_hold`) leaves the wait as it is.
            // So does a workspace the session isn’t in.
            if self.workspace.boot_hold().holds(&chat_id)
                || self.workspace.chat_is_elsewhere(&chat_id)
            {
                continue;
            }
            let Some(entry) = self.book.entry(&chat_id).filter(|entry| !entry.taken) else {
                continue;
            };
            if let Some(since) = entry.resuming_since {
                // However a start failed, this is where it comes out.
                if now - since > STUCK_AFTER && !self.sessions.has_run(&chat_id) {
                    tracing::warn!(chat = %chat_id, "a resend after a usage limit never started");
                    self.book.fail(&chat_id, entry.claim);
                    self.sessions.refresh_limit_wait(&chat_id);
                }
                continue;
            }
            if !self.sessions.limit_turn_wanted(&chat_id) {
                self.book.forget(&chat_id);
                self.sessions.refresh_limit_wait(&chat_id);
                continue;
            }
            if entry.state == LimitWaitState::NoResetTime && !entry.looked_up {
                self.look_up(&chat_id, entry.harness, now).await;
                continue;
            }
            let Some(resets_at) = entry
                .resets_at
                .filter(|_| entry.state == LimitWaitState::Waiting)
            else {
                continue;
            };
            // Ahead of the hold: a device that can't reach the account still
            // owes the strip the truth.
            if now - resets_at > OVERDUE_AFTER {
                self.book
                    .update(&chat_id, |entry| entry.state = LimitWaitState::Overdue);
                self.sessions.refresh_limit_wait(&chat_id);
                continue;
            }
            let due = resets_at
                .checked_add_signed(RESET_MARGIN)
                .is_some_and(|due| now >= due);
            if hold || !due || self.sessions.turn_in_flight(&chat_id) {
                continue;
            }
            match resume(&self.sessions, &self.book, &chat_id, false, now).await {
                Ok(_) => tracing::info!(chat = %chat_id, "resumed after a usage limit"),
                Err(error) => {
                    tracing::warn!(chat = %chat_id, %error, "resuming after a usage limit failed")
                }
            }
        }
    }

    /// No reset time came with the stop: ask the account's usage, once.
    async fn look_up(&self, chat_id: &str, harness: HarnessId, now: DateTime<Utc>) {
        let lookup = lock(&self.lookup).clone();
        let resets_at = lookup(harness)
            .await
            .filter(|at| believable_reset(*at, now));
        self.book.update(chat_id, |entry| {
            entry.looked_up = true;
            // A message or a click during the probe took the entry over.
            let open = entry.state == LimitWaitState::NoResetTime && !entry.resuming();
            if let Some(at) = resets_at.filter(|_| open) {
                entry.resets_at = Some(at);
                entry.state = LimitWaitState::Waiting;
            }
        });
        self.sessions.refresh_limit_wait(chat_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT_TEXT: &str = "Claude usage limit reached — try again after the limit resets.";

    #[test]
    fn a_harness_signal_counts_even_on_a_turn_that_says_it_completed() {
        let signal = Some(LimitStop {
            resets_at: Some(Utc::now()),
            from_text: false,
        });
        for status in [DoneStatus::Errored, DoneStatus::Completed] {
            assert_eq!(limit_stop(status, signal, None, false), signal);
        }
    }

    #[test]
    fn a_person_stopping_the_turn_is_never_a_limit() {
        let signal = Some(LimitStop::default());
        let text = Some(LIMIT_TEXT);
        assert_eq!(
            limit_stop(DoneStatus::Interrupted, signal, text, false),
            None
        );
        assert_eq!(limit_stop(DoneStatus::Errored, signal, text, true), None);
        assert_eq!(limit_stop(DoneStatus::Errored, None, text, true), None);
    }

    #[test]
    fn text_only_counts_as_a_failed_turns_last_error() {
        let stop = limit_stop(DoneStatus::Errored, None, Some(LIMIT_TEXT), false);
        assert_eq!(
            stop,
            Some(LimitStop {
                resets_at: None,
                from_text: true
            })
        );

        let passing = Some("Image generation usage limit exceeded");
        assert_eq!(
            limit_stop(DoneStatus::Completed, None, passing, false),
            None
        );
        for other in [
            "Claude is overloaded right now — try again shortly.",
            "Not logged in · Please run /login",
            "You're out of Cloud credits. Add credits to keep going.",
        ] {
            assert_eq!(
                limit_stop(DoneStatus::Errored, None, Some(other), false),
                None
            );
        }
        assert_eq!(limit_stop(DoneStatus::Errored, None, None, false), None);
    }

    #[test]
    fn a_gap_between_ticks_holds_resumes_until_the_network_can_be_back() {
        let at = |seconds: i64| DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap();
        let mut watch = WakeWatch::default();
        assert!(watch.hold(at(0)), "booting counts as waking");
        assert!(watch.hold(at(15)));
        assert!(!watch.hold(at(30)));
        assert!(!watch.hold(at(45)));
        assert!(watch.hold(at(4 * 3600)), "the lid was closed");
        assert!(!watch.hold(at(4 * 3600 + 30)));
    }

    #[test]
    fn the_nudge_carries_the_request_and_says_why() {
        let prompt = continuation_prompt("fix the build");
        assert!(prompt.contains("usage limit"), "{prompt}");
        assert!(
            prompt.contains("<request>\nfix the build\n</request>"),
            "{prompt}"
        );
    }

    fn book(dir: &Path, state: SidebarPreferencesState) -> Arc<Book> {
        let (_tx, preferences) = watch::channel(state);
        Book::open(dir, preferences)
    }

    fn stopped(book: &Book, chat: &str, message: &str, stop: Option<LimitStop>) {
        let end = TurnEnd {
            message_id: Some(message.to_owned()),
            attachments: vec!["/tmp/shot.png".into()],
            stop,
        };
        book.turn_ended(chat, HarnessId::Mock, end, || false, Utc::now());
    }

    fn in_an_hour() -> Option<LimitStop> {
        Some(LimitStop {
            resets_at: Some(Utc::now() + chrono::Duration::hours(1)),
            from_text: false,
        })
    }

    #[test]
    fn a_book_survives_a_restart_and_a_resume_in_flight_keeps_its_count() {
        let dir = tempfile::tempdir().unwrap();
        let state = SidebarPreferencesState::default();
        let book = self::book(dir.path(), state.clone());
        let stop = in_an_hour();
        stopped(&book, "waiting", "m-waiting", stop);
        stopped(&book, "resuming", "m-resuming", stop);
        let claimed = book.begin_resume("resuming", false, Utc::now()).unwrap();
        assert_eq!(claimed.attachments, ["/tmp/shot.png"]);

        let again = self::book(dir.path(), state.clone());
        assert_eq!(
            again.wait("waiting"),
            Some(LimitWait {
                resets_at: stop.unwrap().resets_at,
                state: LimitWaitState::Waiting
            })
        );
        assert_eq!(
            again.wait("resuming"),
            None,
            "under way, so nothing to show"
        );
        assert_eq!(again.entry("resuming").unwrap().resumes, 1);
        assert_eq!(
            again.entry("waiting").unwrap().attachments,
            ["/tmp/shot.png"]
        );

        std::fs::write(dir.path().join(FILE), "not json").unwrap();
        assert!(self::book(dir.path(), state).chats().is_empty());
    }

    /// An engine dying during each resend mustn't buy three more.
    #[test]
    fn dying_during_resends_doesnt_reset_the_loop_guard() {
        let dir = tempfile::tempdir().unwrap();
        let state = SidebarPreferencesState::default();
        let stop = in_an_hour();
        stopped(&self::book(dir.path(), state.clone()), "c", "m", stop);
        for _ in 0..MAX_RESUMES {
            let book = self::book(dir.path(), state.clone());
            book.begin_resume("c", false, Utc::now()).unwrap();
            stopped(&self::book(dir.path(), state.clone()), "c", "m", stop);
        }
        let book = self::book(dir.path(), state);
        assert_eq!(book.wait("c").unwrap().state, LimitWaitState::GaveUp);
    }

    /// A parked runtime continuing by itself never claims the entry.
    #[test]
    fn a_turn_nobody_dispatched_doesnt_reset_the_loop_guard() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        let stop = in_an_hour();
        stopped(&book, "c", "m", stop);
        book.begin_resume("c", false, Utc::now()).unwrap();
        stopped(&book, "c", "m", stop);
        assert_eq!(book.entry("c").unwrap().resumes, 1);
        stopped(&book, "c", "m", stop);
        assert_eq!(book.entry("c").unwrap().resumes, 1, "not by this either");

        stopped(&book, "c", "a-newer-message", stop);
        assert_eq!(book.entry("c").unwrap().resumes, 0);
    }

    #[test]
    fn a_reset_in_the_past_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        let stop = LimitStop {
            resets_at: Some(Utc::now() - chrono::Duration::minutes(1)),
            from_text: false,
        };
        stopped(&book, "c", "m", Some(stop));
        assert_eq!(
            book.wait("c"),
            Some(LimitWait {
                resets_at: None,
                state: LimitWaitState::NoResetTime
            })
        );
    }

    #[test]
    fn a_reset_too_far_out_is_no_reset_time() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        for at in [
            // Milliseconds read as seconds: about the year 58,800.
            DateTime::from_timestamp(1_793_637_909_000, 0).unwrap(),
            DateTime::<Utc>::MAX_UTC,
            Utc::now() + chrono::Duration::days(36),
        ] {
            let stop = LimitStop {
                resets_at: Some(at),
                from_text: false,
            };
            stopped(&book, "c", "m", Some(stop));
            assert_eq!(
                book.wait("c"),
                Some(LimitWait {
                    resets_at: None,
                    state: LimitWaitState::NoResetTime
                }),
                "{at}"
            );
        }
        let month = LimitStop {
            resets_at: Some(Utc::now() + chrono::Duration::days(31)),
            from_text: false,
        };
        stopped(&book, "c", "m", Some(month));
        assert_eq!(book.wait("c").unwrap().state, LimitWaitState::Waiting);
    }

    /// Saved by a build before the bound, or by hand.
    #[test]
    fn an_absurd_time_in_the_file_is_dropped_on_the_way_in() {
        let dir = tempfile::tempdir().unwrap();
        let state = SidebarPreferencesState::default();
        stopped(
            &self::book(dir.path(), state.clone()),
            "c",
            "m",
            in_an_hour(),
        );
        let path = dir.path().join(FILE);
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        saved["c"]["resetsAt"] = serde_json::to_value(DateTime::<Utc>::MAX_UTC).unwrap();
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(
            self::book(dir.path(), state).wait("c"),
            Some(LimitWait {
                resets_at: None,
                state: LimitWaitState::NoResetTime
            })
        );
    }

    #[test]
    fn the_switch_decides_whether_a_stop_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = SidebarPreferencesState::default();
        state.limit_resume.on = false;
        let book = self::book(dir.path(), state);
        stopped(&book, "c", "m", Some(LimitStop::default()));
        assert_eq!(book.wait("c"), None);
        assert!(!book.holds_queue("c"));
    }

    #[test]
    fn a_stop_that_got_in_first_keeps_a_limit_from_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        let end = TurnEnd {
            message_id: Some("m".into()),
            attachments: Vec::new(),
            stop: in_an_hour(),
        };
        book.turn_ended("c", HarnessId::Mock, end, || true, Utc::now());
        assert_eq!(book.wait("c"), None);
    }

    #[test]
    fn words_alone_hold_the_queue_only_with_a_time_to_wait_for() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        let words = LimitStop {
            resets_at: None,
            from_text: true,
        };
        stopped(&book, "c", "m", Some(words));
        assert_eq!(book.wait("c").unwrap().state, LimitWaitState::NoResetTime);
        assert!(!book.holds_queue("c"), "the words may be wrong");

        book.update("c", |entry| {
            entry.resets_at = in_an_hour().unwrap().resets_at;
            entry.state = LimitWaitState::Waiting;
        });
        assert!(book.holds_queue("c"), "the account's usage backed them up");

        // The harness's own word needs no time to hold it.
        stopped(&book, "c", "m", Some(LimitStop::default()));
        assert_eq!(book.wait("c").unwrap().state, LimitWaitState::NoResetTime);
        assert!(book.holds_queue("c"));
    }

    #[test]
    fn a_crash_reports_stderr_says_nothing_about_a_limit() {
        for crash in [
            "claude exited unexpectedly (exit code 1): quota file not found",
            "codex app-server exited unexpectedly (signal 9): rate limit config invalid",
        ] {
            assert_eq!(
                limit_stop(DoneStatus::Errored, None, Some(crash), false),
                None
            );
        }
    }

    #[test]
    fn a_taken_wait_holds_the_queue_with_nothing_on_show() {
        let dir = tempfile::tempdir().unwrap();
        let book = self::book(dir.path(), SidebarPreferencesState::default());
        stopped(&book, "c", "m", in_an_hour());
        assert!(!book.take("c", Some("m")), "the stopped message itself");
        assert!(book.take("c", Some("m-2")));
        assert!(!book.take("c", Some("m-3")), "already taken");
        assert_eq!(book.wait("c"), None);
        assert!(book.holds_queue("c"));
        assert!(!book.cancel("c"), "a turn is already on its way");
        assert_eq!(book.forget("c"), EndedWait::Nothing);
        book.release_taken("c");
        assert!(!book.holds_queue("c"));
        assert!(!book.keeps("c"));
    }
}
