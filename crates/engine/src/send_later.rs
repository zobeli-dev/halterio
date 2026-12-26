//! Send later (IM14, docs/design/send-later.md): the host comes back for a
//! queued message when its time comes.
//!
//! The message itself is a queue row on the session doc with a `sendAt` time
//! ([`halterio_doc::send_later`]), so it is already durable and every device
//! sees it. What the host needs besides is to know, without opening every
//! doc it holds, which chats to come back to and when: that is the [`Book`],
//! one entry per chat with the soonest time any of its rows waits for, kept
//! in a file in this device's data dir. The drain keeps it up to date each
//! time it looks at a queue (`DocHost::note_send_later`).
//!
//! [`run`] walks the book on the wall clock, like the limit resumes
//! (`limit_resume.rs`): a monotonic timer stops while a laptop sleeps, so it
//! never sleeps longer than [`TICK`] before reading the clock again. A time
//! that passed while the engine was off is simply due at the next boot: the
//! message goes late rather than never.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const FILE: &str = "send-later.json";
/// The longest the runner sleeps without reading the wall clock, and how
/// often it comes back to a chat whose message is due but still waits (a
/// turn is running, an edit is open).
pub const TICK: Duration = Duration::from_secs(15);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The chats with a scheduled message this device hosts.
pub struct Book {
    path: Option<PathBuf>,
    /// Chat id → the soonest `sendAt` among its rows, epoch millis.
    entries: Mutex<BTreeMap<String, i64>>,
    wake: Notify,
    /// The engine is shutting down: nothing more goes out, including a due
    /// message a paused queue would otherwise let through.
    frozen: AtomicBool,
}

impl Book {
    /// The book saved in `data_dir`, or an empty one.
    pub fn open(data_dir: &Path) -> Arc<Self> {
        let path = data_dir.join(FILE);
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "unreadable send-later book: starting empty");
                BTreeMap::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => {
                tracing::warn!(%error, "send-later book unavailable: starting empty");
                BTreeMap::new()
            }
        };
        Arc::new(Self {
            path: Some(path),
            entries: Mutex::new(entries),
            wake: Notify::new(),
            frozen: AtomicBool::new(false),
        })
    }

    /// A book that never touches the disk (tests).
    #[cfg(test)]
    fn in_memory() -> Self {
        Self {
            path: None,
            entries: Mutex::default(),
            wake: Notify::new(),
            frozen: AtomicBool::new(false),
        }
    }

    fn save(&self, entries: &BTreeMap<String, i64>) {
        let Some(path) = &self.path else {
            return;
        };
        let write = || -> std::io::Result<()> {
            let bytes = serde_json::to_vec_pretty(entries)?;
            let temp = path.with_extension("json.tmp");
            std::fs::write(&temp, bytes)?;
            std::fs::rename(temp, path)
        };
        if let Err(error) = write() {
            tracing::warn!(%error, "saving the send-later book failed");
        }
    }

    /// What `chat_id`'s queue now waits for: the soonest `sendAt` of its
    /// rows, or `None` when none has one. Returns whether that changed.
    pub fn note(&self, chat_id: &str, earliest: Option<i64>) -> bool {
        let mut entries = lock(&self.entries);
        let changed = match earliest {
            Some(at) => entries.insert(chat_id.to_owned(), at) != Some(at),
            None => entries.remove(chat_id).is_some(),
        };
        if changed {
            self.save(&entries);
            drop(entries);
            // A sooner time than the runner is sleeping towards.
            self.wake.notify_one();
        }
        changed
    }

    /// Stop keeping `chat_id`: it is gone, or another device hosts it.
    pub fn forget(&self, chat_id: &str) {
        self.note(chat_id, None);
    }

    /// The chats whose soonest time is `now_ms` or earlier.
    pub fn due(&self, now_ms: i64) -> Vec<String> {
        lock(&self.entries)
            .iter()
            .filter(|(_, at)| **at <= now_ms)
            .map(|(chat, _)| chat.clone())
            .collect()
    }

    /// How long the runner may sleep: until the soonest time still ahead,
    /// never longer than [`TICK`].
    pub fn sleep_for(&self, now_ms: i64) -> Duration {
        lock(&self.entries)
            .values()
            .filter(|at| **at > now_ms)
            .min()
            .map_or(TICK, |at| {
                Duration::from_millis((at - now_ms).max(0) as u64).min(TICK)
            })
    }

    /// Engine shutdown: send nothing more.
    pub fn freeze(&self) {
        self.frozen.store(true, Ordering::Release);
    }

    pub fn frozen(&self) -> bool {
        self.frozen.load(Ordering::Acquire)
    }

    #[cfg(test)]
    fn chats(&self) -> Vec<(String, i64)> {
        lock(&self.entries)
            .iter()
            .map(|(chat, at)| (chat.clone(), *at))
            .collect()
    }
}

/// Come back to every chat whose message is due, until `shutdown`. `kick`
/// opens the chat and drains its queue, which sends what may go and notes
/// what still waits.
pub async fn run(
    book: Arc<Book>,
    kick: impl Fn(String) -> BoxFuture<'static, ()>,
    shutdown: CancellationToken,
) {
    loop {
        let now = chrono::Utc::now().timestamp_millis();
        if !book.frozen() {
            for chat in book.due(now) {
                kick(chat).await;
            }
        }
        let sleep = book.sleep_for(chrono::Utc::now().timestamp_millis());
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = book.wake.notified() => {}
            _ = tokio::time::sleep(sleep) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_kept_until_its_queue_has_no_time() {
        let book = Book::in_memory();
        assert!(book.note("a", Some(2_000)));
        assert!(!book.note("a", Some(2_000)), "unchanged");
        assert!(book.note("b", Some(1_000)));
        assert_eq!(book.due(999), Vec::<String>::new());
        assert_eq!(book.due(1_000), ["b"]);
        assert_eq!(book.due(5_000), ["a", "b"]);
        book.forget("b");
        assert!(book.note("a", None));
        assert!(book.chats().is_empty());
    }

    #[test]
    fn the_runner_sleeps_until_the_soonest_time_and_never_past_a_tick() {
        let book = Book::in_memory();
        assert_eq!(book.sleep_for(0), TICK, "nothing to wait for");
        book.note("a", Some(3_000));
        book.note("b", Some(60_000_000));
        assert_eq!(book.sleep_for(1_000), Duration::from_secs(2));
        // Due but still waiting (a turn runs): come back on the tick.
        assert_eq!(book.sleep_for(3_000), TICK);
        book.note("a", None);
        assert_eq!(book.sleep_for(1_000), TICK, "far off: read the clock again");
    }

    #[test]
    fn the_book_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::open(dir.path());
        book.note("chat", Some(1_234));
        drop(book);
        let reopened = Book::open(dir.path());
        assert_eq!(reopened.chats(), [("chat".to_string(), 1_234)]);
        assert_eq!(reopened.due(i64::MAX), ["chat"]);
    }

    #[test]
    fn an_unreadable_book_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{not json").unwrap();
        assert!(Book::open(dir.path()).chats().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_runner_kicks_a_due_chat_and_skips_while_frozen() {
        let book = Arc::new(Book::in_memory());
        let now = chrono::Utc::now().timestamp_millis();
        book.note("due", Some(now - 1));
        book.note("later", Some(now + 3_600_000));
        let kicked = Arc::new(Mutex::new(Vec::new()));
        let shutdown = CancellationToken::new();
        let seen = kicked.clone();
        let runner = tokio::spawn(run(
            book.clone(),
            move |chat| {
                lock(&seen).push(chat);
                Box::pin(async {})
            },
            shutdown.clone(),
        ));
        tokio::time::sleep(Duration::from_millis(10)).await;
        let seen = lock(&kicked).clone();
        assert!(
            !seen.is_empty() && seen.iter().all(|chat| chat == "due"),
            "{seen:?}"
        );
        book.freeze();
        tokio::time::sleep(TICK * 2).await;
        assert_eq!(lock(&kicked).len(), seen.len(), "frozen: nothing more goes");
        shutdown.cancel();
        runner.await.unwrap();
    }
}
