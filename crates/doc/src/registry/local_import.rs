//! What the import of Local work (`halterio_engine::local_import`) needs of a
//! registry beyond live rows: whether a session or project was deleted here,
//! and a session's place in the Hive, copied from the Local registry.

use super::*;
use halterio_proto::hive::{HIVE_PREFIX, HIVE_THREAD_PREFIX};

/// A session's Hive rows, as another registry has them. Only
/// [`RegistryDoc::import_hive_rows`] reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct HiveRows(Vec<(String, BTreeMap<String, Value>)>);

/// Fields the bug's host keeps about work it holds back for a paused bug:
/// that work stays behind, so they would say something untrue.
const STAYS: [&str; 1] = ["held"];

impl RegistryDoc {
    /// Whether `chat_id` was here and was deleted, into Recently deleted or
    /// for good: an import doesn't bring it back.
    pub fn chat_was_deleted(&self, chat_id: &str) -> bool {
        self.overlay_row_or_tombstone(KIND_CHATS, chat_id)
            .is_some_and(|row| row.deleted)
    }

    /// [`Self::chat_was_deleted`], for a project.
    pub fn space_was_deleted(&self, space_id: &str) -> bool {
        self.overlay_row_or_tombstone(KIND_SPACES, space_id)
            .is_some_and(|row| row.deleted)
    }

    /// `chat_id`'s Hive rows: the bug it is, the bug it is a conversation
    /// of. `None` when it is neither.
    pub fn hive_rows(&self, chat_id: &str) -> Option<HiveRows> {
        let is_bug = self.hive_bugs().iter().any(|bug| bug.session_id == chat_id);
        let is_thread = self.hive_thread(chat_id).is_some();
        let rows: Vec<_> = [(is_bug, HIVE_PREFIX), (is_thread, HIVE_THREAD_PREFIX)]
            .into_iter()
            .filter(|(is, _)| *is)
            .filter_map(|(_, prefix)| {
                let id = format!("{prefix}{chat_id}");
                let mut set = self.overlay_row(KIND_PREFERENCES, &id)?.fields;
                set.retain(|field, _| !STAYS.contains(&field.as_str()));
                Some((id, set))
            })
            .collect();
        (!rows.is_empty()).then_some(HiveRows(rows))
    }

    /// Write rows [`Self::hive_rows`] copied. A row that is already here
    /// stays as it is.
    pub fn import_hive_rows(&mut self, rows: &HiveRows) -> Result<(), DocError> {
        for (id, set) in &rows.0 {
            if self
                .overlay_row_or_tombstone(KIND_PREFERENCES, id)
                .is_none()
            {
                self.write(KIND_PREFERENCES, id, OpKind::Upsert, set.clone());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::Species;

    fn chat(id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev", "title": id, "archived": false,
            "createdAt": "2026-12-01T00:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn a_bug_and_its_conversation_keep_their_place_in_the_hive() {
        let now = Utc::now();
        let mut local = RegistryDoc::new("dev");
        for id in ["bug", "thread", "plain"] {
            local.upsert_chat(&chat(id)).unwrap();
        }
        local
            .set_hive_bug("bug", Species::parse("moth"), &["s1".into()], &[], now)
            .unwrap();
        local.set_hive_paused("bug", true).unwrap();
        local.set_hive_held("bug", 3).unwrap();
        local.set_hive_thread("thread", "bug", now).unwrap();
        assert_eq!(local.hive_rows("plain"), None);

        let mut synced = RegistryDoc::new("dev");
        for id in ["bug", "thread"] {
            synced.upsert_chat(&chat(id)).unwrap();
            let rows = local.hive_rows(id).unwrap();
            synced.import_hive_rows(&rows).unwrap();
        }
        let bugs = synced.hive_bugs();
        assert_eq!(bugs.len(), 1);
        assert!(bugs[0].paused, "a paused bug arrives paused");
        assert_eq!(bugs[0].held, 0, "what waited for it stays in Local");
        assert_eq!(bugs[0].space_ids, ["s1"]);
        assert_eq!(synced.hive_threads().len(), 1);

        // A second import changes nothing said here since.
        synced.set_hive_paused("bug", false).unwrap();
        synced
            .import_hive_rows(&local.hive_rows("bug").unwrap())
            .unwrap();
        assert!(!synced.hive_bugs()[0].paused);
    }

    #[test]
    fn a_deleted_session_is_told_from_one_never_seen() {
        let mut doc = RegistryDoc::new("dev");
        doc.upsert_chat(&chat("a")).unwrap();
        assert!(!doc.chat_was_deleted("a"));
        doc.trash_chat("a", None, 1).unwrap();
        assert!(doc.chat_was_deleted("a"));
        assert!(!doc.chat_was_deleted("b"));
    }
}
