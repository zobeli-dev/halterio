//! Continuations on their way (§2, step 0), on the computer that runs them.
//!
//! Just before the target is asked for the new session, the attempt goes to
//! disk with the id it will have. An answer that gets lost, or a restart,
//! then can't make a second session: the next try first asks that target
//! whether the id exists. Nothing here runs by itself at boot.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

const FILE: &str = "chat-continuations.json";

/// One session that may already go on elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub source_device_id: String,
    pub target_device_id: String,
    /// For the sentence when it doesn't answer: it may be unpaired by then.
    pub target_name: String,
    /// The new session's id. It belongs to this target alone.
    pub chat_id: String,
    pub commit: String,
    pub at: DateTime<Utc>,
}

/// The attempts, by the session they continue.
pub struct Attempts {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, Attempt>>,
    running: Mutex<HashSet<String>>,
}

/// One session's turn to be continued, until this is dropped.
pub struct Claim {
    attempts: Arc<Attempts>,
    chat_id: String,
}

impl Drop for Claim {
    fn drop(&mut self) {
        lock(&self.attempts.running).remove(&self.chat_id);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Attempts {
    pub fn open(data_dir: &Path) -> Arc<Self> {
        let path = data_dir.join(FILE);
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "unreadable continuations: starting empty");
                BTreeMap::new()
            }),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(%error, "continuations unavailable: starting empty");
                }
                BTreeMap::new()
            }
        };
        Arc::new(Self {
            path,
            entries: Mutex::new(entries),
            running: Mutex::default(),
        })
    }

    /// `None` while `chat_id` is already being continued.
    pub fn claim(self: &Arc<Self>, chat_id: &str) -> Option<Claim> {
        lock(&self.running)
            .insert(chat_id.to_owned())
            .then(|| Claim {
                attempts: self.clone(),
                chat_id: chat_id.to_owned(),
            })
    }

    pub fn of(&self, chat_id: &str) -> Option<Attempt> {
        lock(&self.entries).get(chat_id).cloned()
    }

    /// On disk before this returns: the target may not be asked otherwise.
    pub fn note(&self, chat_id: &str, attempt: Attempt) -> std::io::Result<()> {
        let mut entries = lock(&self.entries);
        let mut noted = entries.clone();
        noted.insert(chat_id.to_owned(), attempt);
        self.save(&noted)?;
        *entries = noted;
        Ok(())
    }

    /// It is settled. One that stays on disk is only asked about once more.
    pub fn forget(&self, chat_id: &str) {
        let mut entries = lock(&self.entries);
        if entries.remove(chat_id).is_some()
            && let Err(error) = self.save(&entries)
        {
            tracing::warn!(%error, "saving continuations failed");
        }
    }

    fn save(&self, entries: &BTreeMap<String, Attempt>) -> std::io::Result<()> {
        halterio_rpc::private_fs::write_private_atomic(
            &self.path,
            &serde_json::to_vec_pretty(entries)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(chat_id: &str) -> Attempt {
        Attempt {
            source_device_id: "dev-a".into(),
            target_device_id: "dev-b".into(),
            target_name: "Studio".into(),
            chat_id: chat_id.into(),
            commit: "a".repeat(40),
            at: Utc::now(),
        }
    }

    #[test]
    fn an_attempt_outlives_the_engine_until_it_is_settled() {
        let dir = tempfile::tempdir().unwrap();
        Attempts::open(dir.path())
            .note("chat", attempt("new"))
            .unwrap();

        let again = Attempts::open(dir.path());
        assert_eq!(again.of("chat").unwrap().chat_id, "new");
        assert_eq!(again.of("other"), None);
        again.forget("chat");
        assert_eq!(Attempts::open(dir.path()).of("chat"), None);
    }

    #[test]
    fn an_attempt_that_cant_be_written_isnt_there() {
        let dir = tempfile::tempdir().unwrap();
        let attempts = Attempts::open(dir.path());
        // A folder where the file goes: nothing can replace it.
        std::fs::create_dir_all(dir.path().join(FILE).join("in-the-way")).unwrap();
        assert!(attempts.note("chat", attempt("new")).is_err());
        assert_eq!(attempts.of("chat"), None);
    }

    #[test]
    fn one_continuation_per_session_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let attempts = Attempts::open(dir.path());
        let first = attempts.claim("chat");
        assert!(first.is_some());
        assert!(attempts.claim("chat").is_none());
        assert!(attempts.claim("other").is_some());
        drop(first);
        assert!(attempts.claim("chat").is_some());
    }
}
