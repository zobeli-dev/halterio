//! Recently deleted sessions (docs/design/inbox.md, "Trash"). Deleting a
//! session moves it here for [`KEEP_MS`]; Restore brings it back whole, and
//! the engine removes it for good when the time is up (or on Delete now).
//!
//! Storage, in the synced registry: the session's `chats` row is tombstoned
//! as before (with its `sessions` row), so every list that reads chats, on
//! this version or an older one, drops it, and a `trash` row with the same id
//! keeps a copy of the chat row's fields to restore from. An older app never
//! reads `trash` rows: to it the session was deleted, as it always was.

use serde::{Deserialize, Serialize};

/// The registry row kind that holds deleted sessions.
pub const TRASH_KIND: &str = "trash";

/// How long a deleted session is kept: 30 days.
pub const KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// When the device that deleted a session doesn't remove it on time (it's
/// offline, or gone), any desktop engine does after this much longer.
pub const OTHERS_GRACE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// One session in Recently deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedSession {
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub space_id: Option<String>,
    /// The device that ran the session.
    #[serde(default)]
    pub device_id: String,
    /// When it was deleted, epoch ms.
    pub deleted_at_ms: i64,
    /// The device that deleted it, which removes it for good when it's due.
    #[serde(default)]
    pub deleted_by: String,
    /// A session that went with another one (a Cloud session's Cloud side
    /// chats and delegates): it's restored and removed with that one, and not
    /// listed on its own.
    #[serde(default)]
    pub with_session_id: Option<String>,
}

impl TrashedSession {
    /// When it is removed for good, epoch ms.
    pub fn purge_at_ms(&self) -> i64 {
        self.deleted_at_ms.saturating_add(KEEP_MS)
    }

    /// Whether `device` removes it for good at `now_ms`: the device that
    /// deleted it once it's due, any other once the grace has passed too, or
    /// at once when the deleting device is no longer in the account.
    pub fn due_on(&self, device: &str, deleter_known: bool, now_ms: i64) -> bool {
        let due = self.purge_at_ms();
        if self.deleted_by == device || !deleter_known {
            now_ms >= due
        } else {
            now_ms >= due.saturating_add(OTHERS_GRACE_MS)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trashed(by: &str, at: i64) -> TrashedSession {
        TrashedSession {
            session_id: "s".into(),
            title: None,
            space_id: None,
            device_id: "mac".into(),
            deleted_at_ms: at,
            deleted_by: by.into(),
            with_session_id: None,
        }
    }

    #[test]
    fn the_deleting_device_removes_it_after_thirty_days() {
        let row = trashed("mac", 1_000);
        assert_eq!(row.purge_at_ms(), 1_000 + KEEP_MS);
        assert!(!row.due_on("mac", true, 1_000 + KEEP_MS - 1));
        assert!(row.due_on("mac", true, 1_000 + KEEP_MS));
    }

    #[test]
    fn other_devices_wait_out_the_grace_unless_the_deleter_is_gone() {
        let row = trashed("mac", 0);
        assert!(!row.due_on("laptop", true, KEEP_MS));
        assert!(row.due_on("laptop", true, KEEP_MS + OTHERS_GRACE_MS));
        assert!(row.due_on("laptop", false, KEEP_MS));
    }
}
