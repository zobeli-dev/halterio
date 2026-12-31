//! Snoozed sessions (docs/design/inbox.md, T1) in `preferences` rows:
//! `snooze:<chatId>` holds `until` (epoch ms, 0 = not snoozed). One row per
//! session because field names can't carry an id (the edge allows letters and
//! digits only), like the Mesh switches. LWW, and any device may write them.

use super::*;
use halterio_proto::snooze::{SNOOZE_PREFIX, SidebarSnooze};

impl RegistryDoc {
    /// Every set snooze of a session that still exists, expired ones included
    /// (the reader decides with its own clock), by session id.
    pub fn sidebar_snoozes(&self) -> Vec<SidebarSnooze> {
        let mut snoozes: Vec<SidebarSnooze> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(SNOOZE_PREFIX)?;
                let until = row.fields.get("until").and_then(Value::as_i64)?;
                (until > 0 && self.row_exists(KIND_CHATS, id)).then(|| SidebarSnooze {
                    session_id: id.to_owned(),
                    until_ms: until,
                })
            })
            .collect();
        snoozes.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        snoozes
    }

    /// Snooze `chat_id` until `until_ms`, or wake it (`None`).
    pub fn set_chat_snooze(
        &mut self,
        chat_id: &str,
        until_ms: Option<i64>,
    ) -> Result<(), DocError> {
        let id = format!("{SNOOZE_PREFIX}{chat_id}");
        if chat_id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
        {
            return Err(DocError::Schema("Invalid session ID".into()));
        }
        if until_ms.is_some() && !self.row_exists(KIND_CHATS, chat_id) {
            return Err(DocError::Schema("Session no longer exists".into()));
        }
        let until = until_ms.unwrap_or(0).max(0);
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("until", json!(until))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_chat(id: &str) -> Chat {
        Chat {
            id: id.into(),
            device_id: "dev-a".into(),
            title: None,
            archived: false,
            cwd: None,
            branch: None,
            checkout_id: None,
            source_context: None,
            config: None,
            last_message_preview: None,
            last_message_at: None,
            created_at: DateTime::UNIX_EPOCH,
            harness_session_id: None,
            harness_session_cwd: None,
            harness_session_harness: None,
            parent_chat_id: None,
            space_id: None,
            last_seen_at: None,
            room_gen: None,
            continued_from: None,
            continued_to: None,
        }
    }

    #[test]
    fn snoozes_round_trip_and_wake() {
        let mut doc = RegistryDoc::new("dev-a");
        assert!(doc.set_chat_snooze("chat-1", Some(5_000)).is_err());
        doc.upsert_chat(&test_chat("chat-1")).unwrap();
        doc.upsert_chat(&test_chat("chat-2")).unwrap();
        doc.set_chat_snooze("chat-1", Some(5_000)).unwrap();
        doc.set_chat_snooze("chat-2", Some(9_000)).unwrap();
        doc.set_chat_snooze("chat-2", None).unwrap();
        assert!(doc.set_chat_snooze("bad id", Some(1)).is_err());
        let snoozes = doc.sidebar_snoozes();
        assert_eq!(
            snoozes,
            [SidebarSnooze {
                session_id: "chat-1".into(),
                until_ms: 5_000
            }]
        );

        let bytes = doc.to_bytes().unwrap();
        let again = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
        assert_eq!(again.sidebar_snoozes(), snoozes);
    }
}
