//! Retries a turn that failed on a transient provider error (IM20, turn
//! reliability): the provider was overloaded, had a server error, or the
//! connection dropped, after the agent CLI's own retries gave up.
//!
//! Modelled on Q8's [`crate::limit_resume`]: the run loop reports every
//! turn's end to the [`Book`], which keeps at most one retry per session, in a
//! file in this device's data dir so it survives a restart. The retry reaches
//! everyone else as [`NativeTurnOutcome::retry`] on the session's row
//! (`crate::sessions::turn_retry`). [`TurnRetries`] walks the book on a wall
//! clock and sends what is due: the same message again, under its own id, so
//! the transcript gains no second copy; a provider session that already holds
//! part of the turn gets a continuation written by Halterio instead.
//!
//! A message from the person takes the session over and ends the retry, as
//! does a Stop; the queue waits behind a pending retry, as it does behind a
//! limit's resume.
//!
//! [`NativeTurnOutcome::retry`]: halterio_proto::NativeTurnOutcome

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_proto::turn_retry::{
    MAX_RETRIES, TransientCause, TurnRetry, TurnRetryAction, TurnRetryState, retry_delay,
};
use halterio_proto::{HarnessId, SidebarPreferencesState};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::EngineError;
use crate::limit_resume::EndedWait;
use crate::sessions::{Resend, SessionsEngine};
use crate::workspace_host::WorkspaceHost;

const FILE: &str = "turn-retries.json";
/// How often the wall clock is read: the first retry waits 10 s.
const TICK: Duration = Duration::from_secs(1);
/// A retry with no run this long after it was sent never started.
const STUCK_AFTER: chrono::Duration = chrono::Duration::minutes(2);
/// A retry due this long ago when the engine comes back (it was off or the
/// machine slept) is no longer what the person expects to see happen.
const OVERDUE_AFTER: chrono::Duration = chrono::Duration::hours(12);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The wait before retry number `attempt`. `HALTERIO_TURN_RETRY_DELAYS_MS`
/// ("500,500,500") overrides it for tests.
pub(crate) fn delay(attempt: u32) -> chrono::Duration {
    let knob = std::env::var("HALTERIO_TURN_RETRY_DELAYS_MS")
        .ok()
        .map(|text| {
            text.split(',')
                .filter_map(|ms| ms.trim().parse::<i64>().ok())
                .collect::<Vec<_>>()
        })
        .filter(|delays| !delays.is_empty());
    match knob {
        Some(delays) => {
            let ix = (attempt.max(1) as usize - 1).min(delays.len() - 1);
            chrono::Duration::milliseconds(delays[ix])
        }
        None => retry_delay(attempt),
    }
}

/// How a turn ended, for the book.
#[derive(Debug, Default)]
pub struct TurnEnd {
    /// What the person sent for it, when it can be sent again.
    pub message_id: Option<String>,
    /// The images that message went with.
    pub attachments: Vec<String>,
    /// The turn failed on a transient provider error.
    pub cause: Option<TransientCause>,
}

/// What the continuation tells a provider session that already holds part of
/// the failed turn. It says it is Halterio's, not the person's.
pub(crate) fn continuation_prompt(cause: TransientCause, original: &str) -> String {
    let why = match cause {
        TransientCause::Overloaded => "the provider was overloaded",
        TransientCause::ServerError => "the provider had a server error",
        TransientCause::Connection => "the connection to the provider dropped",
    };
    format!(
        "(Sent by Halterio, not the user.) Your previous turn stopped because {why}. Halterio is \
         retrying it. Continue where you left off. Anything you already completed, such as \
         edits, commands or commits, is done: check before repeating it. The request is below \
         for reference; if it is not in your history yet, handle it now.\n\n\
         <request>\n{original}\n</request>"
    )
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// The failed turn's user message.
    message_id: String,
    harness: HarnessId,
    cause: TransientCause,
    /// Failed tries of this message in this round, the first failure
    /// included: retry number `failures` is the one waiting.
    failures: u32,
    due_at: DateTime<Utc>,
    /// The retries ran out. Shown until dismissed; holds nothing.
    #[serde(default)]
    gave_up: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<String>,
    /// When it was sent again; the turn's end decides what comes next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retrying_since: Option<DateTime<Utc>>,
    /// Which send holds this retry; only the holder may start.
    #[serde(skip)]
    claim: Option<u64>,
    /// The retry's run exists, so stopping it is a Stop's job.
    #[serde(skip)]
    started: bool,
    /// A new message took the session, and its run doesn't exist yet.
    #[serde(skip)]
    taken: bool,
}

impl Entry {
    fn retrying(&self) -> bool {
        self.retrying_since.is_some()
    }

    fn release(&mut self) {
        self.retrying_since = None;
        self.claim = None;
        self.started = false;
    }

    fn row(&self) -> Option<TurnRetry> {
        if self.taken {
            return None;
        }
        let (state, attempt, due_at) = if self.gave_up {
            (
                TurnRetryState::GaveUp,
                self.failures.saturating_sub(1).min(MAX_RETRIES),
                None,
            )
        } else if self.retrying() {
            (TurnRetryState::Retrying, self.failures, None)
        } else {
            (TurnRetryState::Waiting, self.failures, Some(self.due_at))
        };
        Some(TurnRetry {
            state,
            attempt,
            due_at,
            cause: self.cause,
        })
    }

    /// Read back from the file: a retry under way gets its grace from this
    /// boot, and one long overdue is dropped (the failure stands).
    fn restored(mut self, now: DateTime<Utc>) -> Option<Self> {
        if self.retrying() {
            self.retrying_since = Some(now);
        } else if !self.gave_up && now - self.due_at > OVERDUE_AFTER {
            return None;
        }
        Some(self)
    }
}

/// What a claimed retry sends.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ClaimedRetry {
    pub claim: u64,
    pub message_id: String,
    pub attachments: Vec<String>,
    pub cause: TransientCause,
}

/// The retries this device owns, one per session.
pub struct Book {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, Entry>>,
    preferences: watch::Receiver<SidebarPreferencesState>,
    /// A change to walk now rather than on the tick.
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
                tracing::warn!(%error, "unreadable turn retries: starting empty");
                BTreeMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(%error, "turn retries unavailable: starting empty");
                BTreeMap::new()
            }
        };
        let now = Utc::now();
        let entries = entries
            .into_iter()
            .filter_map(|(chat, entry)| Some((chat, entry.restored(now)?)))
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
            tracing::warn!(%error, "saving turn retries failed");
        }
    }

    /// Whether automatic retries are on for the account.
    pub fn on(&self) -> bool {
        self.preferences.borrow().turn_retry.on
    }

    /// What `chat_id`'s row says, if anything.
    pub fn row(&self, chat_id: &str) -> Option<TurnRetry> {
        lock(&self.entries).get(chat_id).and_then(Entry::row)
    }

    /// Queued messages wait behind a pending retry: the turn they were
    /// queued after isn't over until it has had its retries. A retry that
    /// gave up holds nothing.
    pub fn holds_queue(&self, chat_id: &str) -> bool {
        lock(&self.entries)
            .get(chat_id)
            .is_some_and(|entry| entry.taken || entry.retrying() || !entry.gave_up)
    }

    fn chats(&self) -> Vec<String> {
        lock(&self.entries).keys().cloned().collect()
    }

    fn entry(&self, chat_id: &str) -> Option<Entry> {
        lock(&self.entries).get(chat_id).cloned()
    }

    /// Whether this device still keeps an entry for `chat_id`, shown or not.
    #[doc(hidden)]
    pub fn keeps(&self, chat_id: &str) -> bool {
        lock(&self.entries).contains_key(chat_id)
    }

    /// A message is about to run. Anything but the failed message itself
    /// takes the session over: the retry stops showing at once, and holds the
    /// queue until [`Self::release_taken`]. Returns whether it took one.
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

    /// The message that took the session is running, or isn't going to.
    pub fn release_taken(&self, chat_id: &str) {
        let mut entries = lock(&self.entries);
        if entries.get(chat_id).is_some_and(|entry| entry.taken) {
            entries.remove(chat_id);
            self.save(&entries);
        }
    }

    /// A turn ended. `stopped` says whether a person stopped it, asked under
    /// the book's lock as for limits. `on`: automatic retries are on and the
    /// session still wants its turn.
    pub fn turn_ended(
        &self,
        chat_id: &str,
        harness: HarnessId,
        end: TurnEnd,
        on: bool,
        stopped: impl FnOnce() -> bool,
        now: DateTime<Utc>,
    ) {
        let TurnEnd {
            message_id,
            attachments,
            cause,
        } = end;
        let mut entries = lock(&self.entries);
        let previous = entries.remove(chat_id);
        let changed = previous.is_some();
        // The count follows the message, however its turn came to run.
        let previous = previous.filter(|entry| Some(&entry.message_id) == message_id.as_ref());
        let failures = previous.as_ref().map_or(0, |entry| entry.failures);
        let attachments = match previous {
            Some(entry) if attachments.is_empty() => entry.attachments,
            _ => attachments,
        };
        let (Some(cause), Some(message_id), true) = (cause, message_id, on && !stopped()) else {
            if changed {
                self.save(&entries);
            }
            return;
        };
        let failures = failures + 1;
        let gave_up = failures > MAX_RETRIES;
        entries.insert(
            chat_id.to_owned(),
            Entry {
                message_id,
                harness,
                cause,
                failures,
                due_at: now + delay(failures),
                gave_up,
                attachments,
                retrying_since: None,
                claim: None,
                started: false,
                taken: false,
            },
        );
        self.save(&entries);
        drop(entries);
        self.wake.notify_one();
    }

    /// The person's Cancel, or Dismiss after giving up. Returns whether it
    /// applied: a retry whose run exists is past it.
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

    /// End `chat_id`'s retry whatever its state, short of a new message's
    /// hold on the queue (a Stop), and say what it found.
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

    /// Every retry not yet sent: the switch went off.
    fn forget_waiting(&self) -> Vec<String> {
        let mut entries = lock(&self.entries);
        let waiting: Vec<String> = entries
            .iter()
            .filter(|(_, entry)| !entry.taken && !entry.retrying() && !entry.gave_up)
            .map(|(chat, _)| chat.clone())
            .collect();
        for chat in &waiting {
            entries.remove(chat);
        }
        if !waiting.is_empty() {
            self.save(&entries);
        }
        waiting
    }

    /// The engine is going down because its account signed out.
    pub fn forget_all(&self) {
        let mut entries = lock(&self.entries);
        entries.clear();
        self.save(&entries);
    }

    /// The last check before a retry's run exists, under the run lock.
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

    /// Take `chat_id`'s retry to send it. The person's Retry now after the
    /// retries ran out starts a fresh round.
    pub(crate) fn begin_retry(
        &self,
        chat_id: &str,
        by_person: bool,
        now: DateTime<Utc>,
    ) -> Option<ClaimedRetry> {
        let mut entries = lock(&self.entries);
        let entry = entries
            .get_mut(chat_id)
            .filter(|entry| !entry.retrying() && !entry.taken)?;
        if entry.gave_up {
            if !by_person {
                return None;
            }
            entry.gave_up = false;
            entry.failures = 0;
        }
        let claim = self.last_claim.fetch_add(1, Ordering::Relaxed) + 1;
        entry.retrying_since = Some(now);
        entry.claim = Some(claim);
        entry.started = false;
        let claimed = ClaimedRetry {
            claim,
            message_id: entry.message_id.clone(),
            attachments: entry.attachments.clone(),
            cause: entry.cause,
        };
        self.save(&entries);
        Some(claimed)
    }

    /// A claimed retry that didn't go out, and can later.
    fn put_back(&self, chat_id: &str, claim: u64) {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get_mut(chat_id)
            && entry.claim == Some(claim)
        {
            entry.release();
            self.save(&entries);
        }
    }

    /// The retry `claim` holds won't start: the failure stands, and the row
    /// says the retrying stopped. `None` is one restored from the file.
    pub(crate) fn fail(&self, chat_id: &str, claim: Option<u64>) {
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get_mut(chat_id)
            && entry.claim == claim
        {
            entry.release();
            entry.gave_up = true;
            self.save(&entries);
        }
    }

    /// [`Self::forget`], for one send only.
    fn forget_claim(&self, chat_id: &str, claim: u64) {
        let same = lock(&self.entries)
            .get(chat_id)
            .is_some_and(|entry| entry.claim == Some(claim));
        if same {
            self.forget(chat_id);
        }
    }
}

/// Cancel or Retry now, on this device, which hosts the session.
pub(crate) async fn act(
    sessions: &SessionsEngine,
    chat_id: &str,
    action: TurnRetryAction,
) -> Result<bool, EngineError> {
    let Some(book) = sessions.retry_book() else {
        return Ok(false);
    };
    match action {
        TurnRetryAction::Cancel => {
            let cancelled = book.cancel(chat_id);
            sessions.refresh_limit_wait(chat_id);
            Ok(cancelled)
        }
        TurnRetryAction::RetryNow => {
            if sessions.turn_in_flight(chat_id) {
                return Ok(false);
            }
            retry(sessions, &book, chat_id, true, Utc::now()).await
        }
    }
}

async fn retry(
    sessions: &SessionsEngine,
    book: &Book,
    chat_id: &str,
    by_person: bool,
    now: DateTime<Utc>,
) -> Result<bool, EngineError> {
    let Some(claimed) = book.begin_retry(chat_id, by_person, now) else {
        return Ok(false);
    };
    sessions.refresh_limit_wait(chat_id);
    let sent = sessions.retry_failed_turn(chat_id, &claimed).await;
    let outcome = match sent {
        Ok(Resend::Sent) => Ok(true),
        Ok(Resend::MovedOn) => {
            book.forget_claim(chat_id, claimed.claim);
            Ok(false)
        }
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

/// The `TurnRetry` RPC's parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Params {
    pub chat_id: String,
    pub action: TurnRetryAction,
}

#[derive(Clone)]
pub struct TurnRetries {
    book: Arc<Book>,
    sessions: SessionsEngine,
    workspace: WorkspaceHost,
    shutdown: CancellationToken,
}

impl TurnRetries {
    /// Retries survive a restart: their rows are back before the first tick.
    pub fn start(book: Arc<Book>, sessions: SessionsEngine, workspace: WorkspaceHost) -> Self {
        for chat_id in book.chats() {
            sessions.refresh_limit_wait(&chat_id);
        }
        let service = Self {
            book,
            sessions,
            workspace,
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

    /// Cancel or Retry now, as the RPC does.
    pub async fn act(&self, chat_id: &str, action: TurnRetryAction) -> Result<bool, EngineError> {
        act(&self.sessions, chat_id, action).await
    }

    /// Whether this device still keeps a retry for `chat_id`, shown or not.
    #[doc(hidden)]
    pub fn keeps(&self, chat_id: &str) -> bool {
        self.book.keeps(chat_id)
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
                changed = preferences.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            self.review(Utc::now()).await;
        }
    }

    /// Walk the retries as of `now`: end the ones nobody wants, send what is
    /// due.
    pub async fn review(&self, now: DateTime<Utc>) {
        // Turning the switch off ends every retry not yet sent.
        if !self.book.on() {
            for chat_id in self.book.forget_waiting() {
                self.sessions.refresh_limit_wait(&chat_id);
            }
        }
        for chat_id in self.book.chats() {
            if self.shutdown.is_cancelled() {
                return;
            }
            // A held boot (`boot_hold`) leaves the retry as it is.
            // So does a workspace the session isn’t in.
            if self.workspace.boot_hold().holds(&chat_id)
                || self.workspace.chat_is_elsewhere(&chat_id)
            {
                continue;
            }
            let Some(entry) = self.book.entry(&chat_id).filter(|entry| !entry.taken) else {
                continue;
            };
            if let Some(since) = entry.retrying_since {
                if now - since > STUCK_AFTER && !self.sessions.has_run(&chat_id) {
                    tracing::warn!(chat = %chat_id, "a retry after a provider error never started");
                    self.book.fail(&chat_id, entry.claim);
                    self.sessions.refresh_limit_wait(&chat_id);
                }
                continue;
            }
            if !self.sessions.retry_turn_wanted(&chat_id) {
                self.book.forget(&chat_id);
                self.sessions.refresh_limit_wait(&chat_id);
                continue;
            }
            if entry.gave_up || now < entry.due_at || self.sessions.turn_in_flight(&chat_id) {
                continue;
            }
            match retry(&self.sessions, &self.book, &chat_id, false, now).await {
                Ok(true) => tracing::info!(
                    chat = %chat_id,
                    attempt = entry.failures,
                    "retried a turn after a provider error"
                ),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(chat = %chat_id, %error, "retrying a turn failed")
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "turn_retry_tests.rs"]
mod tests;
