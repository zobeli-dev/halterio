//! Pausing a bug (docs/design/hive.md §5, step H11).
//!
//! A paused bug takes no turn nobody typed. What would have woken it waits
//! here, on its host, and goes to it as one message when the person resumes
//! it:
//!
//! - its crew's reports (`parent_wake`), still saved to `reports/` first;
//! - news about its crew's pull requests (`hive_wake`).
//!
//! Its timers skip instead (`SkipReason::Paused`, `automations`), a goal
//! waits (`goals`), and "Fix failing checks" waits as for a busy session
//! (`auto_fix_ci`). The person's own messages, a message sent later, a turn
//! retried, another session's `send_message` and the crew's work go on.
//!
//! What waits is kept in `hive-held.json` beside the engine's other stores,
//! at most [`MAX_HELD`] a bug (the oldest go first, and are counted). Its
//! host publishes the count in the bug's row (`held`), so every device can
//! say "Paused · 3 waiting".
//!
//! Exactly once across a restart:
//!
//! - Each held item may carry a key (a crew report's turn, a pull request's
//!   news and what the bug was told before it). A key is remembered from the
//!   hold until its sender has saved that it went ([`HeldStore::settled`]),
//!   so the same report or news found again after a restart in between is
//!   neither held twice nor sent as well. Only for that window: a pull
//!   request's told state can come back to an earlier value, and later news
//!   with the same key is new news.
//! - Delivering writes the message, with the id its Run will carry, to the
//!   store before the Run is queued, and clears it after. A restart that
//!   finds one looks for that id in the bug's commands: there, it went; not
//!   there, it goes now. The items leave the store in the same write, so
//!   nothing is held and delivered at once.
//!
//! The loop wakes when the sessions, the rows or the store change; it ticks
//! only while a message waits for its bug to be free.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_doc::SessionCommandPayload;
use halterio_proto::hive::HiveBug;
use halterio_proto::view::{Indicator, effective_indicator};
use halterio_proto::{Chat, Session};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::DocHost;
use crate::auto_fix_ci::DocHostRequests;
use crate::workspace_host::WorkspaceHost;

pub const STORE_FILE: &str = "hive-held.json";

/// The first line of the message a resumed bug gets.
pub const RESUME_HEADER: &str =
    "[Held for you while the person paused you, from Halterio. Nobody typed this.]";

/// How many items wait for one bug; the oldest go first.
pub const MAX_HELD: usize = 30;

/// How many keys a bug remembers ([`HeldStore::taken`]).
const KEYS_KEPT: usize = 100;

/// How often a message waiting for its bug to be free is tried again when
/// nothing else wakes the loop (a queued message the person removed).
const RETRY: Duration = Duration::from_secs(30);

/// Whether `prompt` is a message this module sent ([`resume_message`]).
pub fn is_resume(prompt: &str) -> bool {
    prompt.lines().next() == Some(RESUME_HEADER)
}

/// The line a lead's resume message ends with (`crate::hive::lead_prompt`).
pub fn resume_line(name: &str) -> String {
    format!(
        "[Halterio: you lead this crew as {name}. The person paused you and has resumed you: \
above is what your crew reported and the pull request news that came meanwhile. Your guide has \
your crew as it is now and what changed since your last turn; don't copy it into your notes. If \
what needs the person changed, or something finished they should hear about, rewrite your digest \
(the Halterio `hive_file` tool, file `digest`, mode `replace`: Needs you, New), and tell the \
person only what needs them.]"
    )
}

/// Whether `chat_id` is a bug the person paused.
pub fn paused(bugs: &[HiveBug], chat_id: &str) -> bool {
    halterio_proto::hive::bug(bugs, chat_id).is_some_and(|bug| bug.paused)
}

/// What a held item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeldKind {
    /// A crew session's report (`parent_wake`).
    Report,
    /// News about a crew session's pull request (`hive_wake`).
    News,
}

/// One thing that waits for a paused bug: one block of the message it gets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldItem {
    pub kind: HeldKind,
    pub at: DateTime<Utc>,
    pub text: String,
}

/// A resume message on its way: saved before its Run is queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sending {
    message_id: String,
    text: String,
    items: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// By bug, the oldest first.
    #[serde(default)]
    held: BTreeMap<String, Vec<HeldItem>>,
    /// By bug: how many were let go to stay within [`MAX_HELD`].
    #[serde(default)]
    dropped: BTreeMap<String, u32>,
    /// By bug: the keys of what it has had held, the newest last.
    #[serde(default)]
    keys: BTreeMap<String, VecDeque<String>>,
    /// By bug: the resume message on its way.
    #[serde(default)]
    sending: BTreeMap<String, Sending>,
}

/// What waits for paused bugs on this host. One per store root in the
/// process ([`HeldStore::at`]), so `parent_wake`, `hive_wake` and the loop
/// share it.
pub struct HeldStore {
    path: PathBuf,
    state: Mutex<Stored>,
    /// Something was held: the loop publishes the count.
    changed: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl HeldStore {
    /// The store under `store_root`, shared in this process.
    pub fn at(store_root: &Path) -> Arc<Self> {
        static STORES: OnceLock<Mutex<HashMap<PathBuf, Weak<HeldStore>>>> = OnceLock::new();
        let path = store_root.join(STORE_FILE);
        let mut stores = lock(STORES.get_or_init(Default::default));
        if let Some(store) = stores.get(&path).and_then(Weak::upgrade) {
            return store;
        }
        stores.retain(|_, store| store.strong_count() > 0);
        let store = Arc::new(Self::open(path.clone()));
        stores.insert(path, Arc::downgrade(&store));
        store
    }

    fn open(path: PathBuf) -> Self {
        let stored = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            state: Mutex::new(stored),
            changed: Notify::new(),
        }
    }

    fn save(&self, stored: &Stored) {
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(stored)?)?;
            std::fs::rename(&tmp, &self.path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving what waits for paused bugs failed");
        }
    }

    /// Keep `text` for `bug` until it is resumed. With a `key` the bug has
    /// had held before, nothing changes: false.
    pub fn hold(&self, bug: &str, kind: HeldKind, text: String, key: Option<String>) -> bool {
        let mut stored = lock(&self.state);
        if let Some(key) = &key {
            let keys = stored.keys.entry(bug.to_owned()).or_default();
            if keys.contains(key) {
                return false;
            }
            keys.push_back(key.clone());
            while keys.len() > KEYS_KEPT {
                keys.pop_front();
            }
        }
        let items = stored.held.entry(bug.to_owned()).or_default();
        items.push(HeldItem {
            kind,
            at: Utc::now(),
            text,
        });
        let over = items.len().saturating_sub(MAX_HELD);
        if over > 0 {
            items.drain(..over);
            *stored.dropped.entry(bug.to_owned()).or_default() += over as u32;
        }
        self.save(&stored);
        drop(stored);
        self.changed.notify_one();
        true
    }

    /// The sender saved that what carries `keys` went (held): a restart
    /// won't find it again, so the keys go. Later news under the same key is
    /// new news.
    pub fn settled(&self, bug: &str, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let mut stored = lock(&self.state);
        let Some(kept) = stored.keys.get_mut(bug) else {
            return;
        };
        let before = kept.len();
        kept.retain(|key| !keys.contains(key));
        if kept.len() == before {
            return;
        }
        if kept.is_empty() {
            stored.keys.remove(bug);
        }
        self.save(&stored);
    }

    /// Whether `bug` has had `key` held and its sender hasn't saved that yet
    /// ([`Self::settled`]): what carries it goes with the resume message.
    pub fn taken(&self, bug: &str, key: &str) -> bool {
        lock(&self.state)
            .keys
            .get(bug)
            .is_some_and(|keys| keys.iter().any(|k| k == key))
    }

    /// Tests: `bug` knows `key` as held and not yet settled, as in the
    /// moment between a hold and its sender's save.
    #[cfg(test)]
    pub(crate) fn remember(&self, bug: &str, key: String) {
        lock(&self.state)
            .keys
            .entry(bug.to_owned())
            .or_default()
            .push_back(key);
    }

    /// How many things wait for `bug`.
    pub fn count(&self, bug: &str) -> u32 {
        lock(&self.state)
            .held
            .get(bug)
            .map_or(0, |items| items.len() as u32)
    }

    /// The bugs with something held or on its way.
    fn bugs(&self) -> Vec<String> {
        let stored = lock(&self.state);
        let mut bugs: Vec<String> = stored
            .held
            .keys()
            .chain(stored.sending.keys())
            .cloned()
            .collect();
        bugs.sort();
        bugs.dedup();
        bugs
    }

    fn sending(&self, bug: &str) -> Option<Sending> {
        lock(&self.state).sending.get(bug).cloned()
    }

    /// Turn what is held for `bug` into its resume message, saved as on its
    /// way with a new message id, in one write. `None` when nothing is held.
    fn begin(&self, bug: &str, name: &str) -> Option<Sending> {
        let mut stored = lock(&self.state);
        let items = stored.held.remove(bug).filter(|items| !items.is_empty())?;
        let dropped = stored.dropped.remove(bug).unwrap_or(0);
        let sending = Sending {
            message_id: uuid::Uuid::new_v4().to_string(),
            text: resume_message(name, &items, dropped),
            items: items.len(),
        };
        stored.sending.insert(bug.to_owned(), sending.clone());
        self.save(&stored);
        Some(sending)
    }

    /// The message `message_id` is in the bug's commands: it went.
    fn finish(&self, bug: &str, message_id: &str) {
        let mut stored = lock(&self.state);
        if stored
            .sending
            .get(bug)
            .is_some_and(|sending| sending.message_id == message_id)
        {
            stored.sending.remove(bug);
            self.save(&stored);
        }
    }

    /// `bug` was archived or deleted: what waits for it goes.
    fn forget(&self, bug: &str) -> usize {
        let mut stored = lock(&self.state);
        let items = stored.held.remove(bug).map_or(0, |items| items.len());
        let sending = stored.sending.remove(bug).is_some();
        let dropped = stored.dropped.remove(bug).is_some();
        let keys = stored.keys.remove(bug).is_some();
        if items > 0 || sending || dropped || keys {
            self.save(&stored);
        }
        items
    }
}

/// The message a resumed bug gets: what came while it was paused, the oldest
/// first, a block each.
pub fn resume_message(name: &str, items: &[HeldItem], dropped: u32) -> String {
    let count = match items.len() {
        1 => "1 thing came in".to_owned(),
        n => format!("{n} things came in"),
    };
    let blocks: Vec<&str> = items.iter().map(|item| item.text.trim()).collect();
    let mut text = format!(
        "{RESUME_HEADER}\n\nWhile {name} was paused, {count}. Oldest first:\n\n{}",
        blocks.join("\n\n---\n\n")
    );
    if dropped > 0 {
        let earlier = if dropped == 1 {
            "1 earlier one didn’t fit".to_owned()
        } else {
            format!("{dropped} earlier ones didn’t fit")
        };
        text.push_str(&format!(
            "\n\n{earlier}; every crew report is in reports/ (hive_file, file `report`)."
        ));
    }
    text.push_str(
        "\n\nAct on what needs it (send_message gives a crew session its next step; read_chat shows what it did), or tell the person what needs them. If nothing does, reply briefly.",
    );
    text
}

/// How a resume message reaches a bug. A trait so tests can stand in for the
/// session docs.
pub trait ResumeMail: Send + Sync {
    /// Whether messages wait in the session's queue.
    fn queued(&self, chat_id: &str) -> bool;
    /// Start a turn in `chat` with `text`, its Run carrying `message_id`.
    fn send(&self, chat: &Chat, text: &str, message_id: &str) -> Result<(), String>;
    /// Whether the session's commands hold a Run with `message_id`.
    fn sent(&self, chat_id: &str, message_id: &str) -> bool;
}

/// [`ResumeMail`] through the session docs.
pub struct DocHostResumeMail {
    requests: DocHostRequests,
}

impl DocHostResumeMail {
    pub fn new(doc_host: DocHost, workspace: WorkspaceHost) -> Self {
        Self {
            requests: DocHostRequests {
                doc_host,
                workspace,
            },
        }
    }
}

impl ResumeMail for DocHostResumeMail {
    /// A message scheduled for later (IM14) doesn't count until its time:
    /// the resume message isn't held behind next week's message.
    fn queued(&self, chat_id: &str) -> bool {
        let now_ms = Utc::now().timestamp_millis();
        self.requests
            .doc_host
            .open(chat_id)
            .ok()
            .and_then(|handle| handle.doc().read_queue().ok())
            .is_some_and(|queue| queue.iter().any(|row| !row.waiting(now_ms)))
    }

    fn send(&self, chat: &Chat, text: &str, message_id: &str) -> Result<(), String> {
        self.requests.send_as(chat, text, message_id)
    }

    fn sent(&self, chat_id: &str, message_id: &str) -> bool {
        let Ok(handle) = self.requests.doc_host.open(chat_id) else {
            return false;
        };
        handle.doc().read_commands().is_ok_and(|commands| {
            commands.iter().any(|command| {
                matches!(&command.payload, SessionCommandPayload::Run { message_id: id, .. } if id == message_id)
            })
        })
    }
}

/// Delivers what was held once a bug is resumed (or leaves the Hive), and
/// keeps each paused bug's `held` count current.
#[derive(Clone)]
pub struct HivePause {
    inner: Arc<Inner>,
}

struct Inner {
    workspace: WorkspaceHost,
    mail: Arc<dyn ResumeMail>,
    store: Arc<HeldStore>,
    shutdown: CancellationToken,
}

impl HivePause {
    /// Not started: tests call [`Self::step`].
    pub fn new(workspace: WorkspaceHost, mail: Arc<dyn ResumeMail>, store_root: &Path) -> Self {
        Self {
            inner: Arc::new(Inner {
                workspace,
                mail,
                store: HeldStore::at(store_root),
                shutdown: CancellationToken::new(),
            }),
        }
    }

    /// `sessions` is this device's own watch: a bug's held items come only
    /// from its own host.
    pub fn start(
        workspace: WorkspaceHost,
        mail: Arc<dyn ResumeMail>,
        sessions: watch::Receiver<Vec<Session>>,
        store_root: &Path,
    ) -> Self {
        let service = Self::new(workspace, mail, store_root);
        let running = service.clone();
        service.inner.workspace.boot_hold().when_released(move || {
            tokio::spawn(running.run(sessions));
        });
        service
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    async fn run(self, mut sessions: watch::Receiver<Vec<Session>>) {
        let mut preferences = self.inner.workspace.watch_sidebar_preferences();
        let mut chats = self.inner.workspace.watch_chats();
        loop {
            let live = sessions.borrow_and_update().clone();
            let waiting = self.step(&live);
            let retry = async {
                if waiting {
                    tokio::time::sleep(RETRY).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                changed = sessions.changed() => if changed.is_err() { return },
                changed = preferences.changed() => if changed.is_err() { return },
                changed = chats.changed() => if changed.is_err() { return },
                () = self.inner.store.changed.notified() => {}
                () = retry => {}
            }
        }
    }

    /// One look at every bug with something held or on its way. True when a
    /// message still waits for its bug to be free.
    pub fn step(&self, sessions: &[Session]) -> bool {
        let store = &self.inner.store;
        let bugs = store.bugs();
        if bugs.is_empty() {
            return false;
        }
        let workspace = &self.inner.workspace;
        let rows = workspace.hive_bugs();
        let now = Utc::now();
        let mut waiting = false;
        for id in bugs {
            let Ok(Some(chat)) = workspace.chat(&id) else {
                // Deleted for good: nothing to deliver to. A session this
                // registry doesn't know yet may still come.
                if workspace.chat_gone_for_good(&id) {
                    self.forget(&id, &rows);
                }
                continue;
            };
            if chat.device_id != workspace.device_id() {
                continue;
            }
            // Settled: nothing more is for it, unless one of its conversations
            // still leads (H13). Their crew's reports and news wait under the
            // bug, and the resume message un-settles it when it goes.
            if chat.archived && crate::hive_threads::live_threads(workspace, &id).is_empty() {
                self.forget(&id, &rows);
                continue;
            }
            let free = || {
                let live = sessions.iter().find(|session| session.chat_id == id);
                !matches!(
                    effective_indicator(live, now),
                    Indicator::Working | Indicator::AwaitingInput
                ) && !self.inner.mail.queued(&id)
            };
            // A message on its way first: did it go before a restart?
            if let Some(sending) = store.sending(&id) {
                if self.inner.mail.sent(&id, &sending.message_id) {
                    store.finish(&id, &sending.message_id);
                } else if paused(&rows, &id) {
                    // Paused again before it went: it waits for the next
                    // resume, and counts as waiting.
                    self.publish(&id, sending.items as u32 + store.count(&id), &rows);
                    continue;
                } else if free() {
                    self.send(&chat, &sending);
                    waiting |= store.sending(&id).is_some();
                } else {
                    waiting = true;
                }
                if store.sending(&id).is_some() {
                    continue;
                }
            }
            let count = store.count(&id);
            if paused(&rows, &id) {
                self.publish(&id, count, &rows);
                continue;
            }
            if count == 0 {
                self.publish(&id, 0, &rows);
                continue;
            }
            // Resumed, or out of the Hive: it all goes, once it is free.
            if !free() {
                waiting = true;
                continue;
            }
            let name = chat
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .unwrap_or("this bug")
                .to_owned();
            if let Some(sending) = store.begin(&id, &name) {
                self.publish(&id, 0, &rows);
                self.send(&chat, &sending);
                waiting |= store.sending(&id).is_some();
            }
        }
        waiting
    }

    fn send(&self, chat: &Chat, sending: &Sending) {
        match self
            .inner
            .mail
            .send(chat, &sending.text, &sending.message_id)
        {
            Ok(()) => {
                tracing::info!(bug = %chat.id, items = sending.items, "told a resumed bug what waited for it");
                self.inner.store.finish(&chat.id, &sending.message_id);
            }
            // It stays on its way: tried again on the next look.
            Err(error) => {
                tracing::warn!(bug = %chat.id, %error, "telling a resumed bug what waited for it failed");
            }
        }
    }

    /// The row's `held` count, written only when it changed. A row out of the
    /// Hive isn't in `rows`: the registry compares (joining again keeps the
    /// row's fields, so a stale count would come back with it).
    fn publish(&self, id: &str, count: u32, rows: &[HiveBug]) {
        let shown = rows
            .iter()
            .find(|bug| bug.session_id == id)
            .map(|bug| bug.held);
        if shown == Some(count) {
            return;
        }
        if let Err(error) = self.inner.workspace.set_hive_held(id, count) {
            tracing::warn!(bug = %id, %error, "publishing what waits for a paused bug failed");
        }
    }

    fn forget(&self, id: &str, rows: &[HiveBug]) {
        let dropped = self.inner.store.forget(id);
        if dropped > 0 {
            tracing::info!(bug = %id, dropped, "dropped what waited for an archived or deleted bug");
        }
        self.publish(id, 0, rows);
    }
}

#[cfg(test)]
#[path = "hive_pause_tests.rs"]
mod tests;
