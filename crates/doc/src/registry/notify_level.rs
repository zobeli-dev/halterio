//! Sessions' notification levels (IM15, docs/design/inbox.md) in
//! `preferences` rows: `notify:<chatId>` holds `level` ("all", "needsYou" or
//! "muted"). One row per session because field names can't carry an id, like
//! the snoozes. LWW, and any device may write them; "all" is written rather
//! than deleted, and a write is stamped after the level it replaces, so a
//! later change from another device wins even when clocks disagree.

use super::*;
use halterio_proto::notify_level::{NOTIFY_LEVEL_PREFIX, NotifyLevel, SessionNotifyLevel};

fn row_id(chat_id: &str) -> Result<String, DocError> {
    let id = format!("{NOTIFY_LEVEL_PREFIX}{chat_id}");
    if chat_id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
    {
        return Err(DocError::Schema("Invalid session ID".into()));
    }
    Ok(id)
}

impl RegistryDoc {
    /// Every level other than "All activity" of a session that still exists,
    /// by session id.
    pub fn notify_levels(&self) -> Vec<SessionNotifyLevel> {
        let mut levels: Vec<SessionNotifyLevel> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter_map(|row| {
                let id = row.id.strip_prefix(NOTIFY_LEVEL_PREFIX)?;
                let level = NotifyLevel::parse(row.fields.get("level")?.as_str()?);
                (level != NotifyLevel::All && self.row_exists(KIND_CHATS, id)).then(|| {
                    SessionNotifyLevel {
                        session_id: id.to_owned(),
                        level,
                    }
                })
            })
            .collect();
        levels.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        levels
    }

    /// Set the level of every session in `chat_ids`, all or none: one unknown
    /// or deleted session refuses the whole change.
    pub fn set_chat_notify_level(
        &mut self,
        chat_ids: &[String],
        level: NotifyLevel,
    ) -> Result<(), DocError> {
        if chat_ids.is_empty() {
            return Err(DocError::Schema("No session given".into()));
        }
        let mut rows = Vec::with_capacity(chat_ids.len());
        for chat_id in chat_ids {
            let id = row_id(chat_id)?;
            if !self.row_exists(KIND_CHATS, chat_id) {
                return Err(DocError::Schema("Session no longer exists".into()));
            }
            rows.push(id);
        }
        for id in rows {
            // A change is the person's latest word on this session: never
            // stamp it at or before the level it replaces, even when another
            // device's clock runs ahead.
            let seen = self
                .overlay_row(KIND_PREFERENCES, &id)
                .and_then(|row| row.max_clock().map(str::to_owned));
            self.observe_clock(seen.as_deref());
            self.write(
                KIND_PREFERENCES,
                &id,
                OpKind::Upsert,
                fields([("level", json!(level.as_str()))]),
            );
        }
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

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn levels_round_trip_and_reset_to_all() {
        let mut doc = RegistryDoc::new("dev-a");
        assert!(
            doc.set_chat_notify_level(&ids(&["c1"]), NotifyLevel::Muted)
                .is_err()
        );
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.upsert_chat(&test_chat("c2")).unwrap();
        doc.set_chat_notify_level(&ids(&["c1"]), NotifyLevel::Muted)
            .unwrap();
        doc.set_chat_notify_level(&ids(&["c2"]), NotifyLevel::NeedsYou)
            .unwrap();
        doc.set_chat_notify_level(&ids(&["c2"]), NotifyLevel::All)
            .unwrap();
        assert!(
            doc.set_chat_notify_level(&ids(&["bad id"]), NotifyLevel::Muted)
                .is_err()
        );
        let levels = doc.notify_levels();
        assert_eq!(
            levels,
            [SessionNotifyLevel {
                session_id: "c1".into(),
                level: NotifyLevel::Muted
            }]
        );
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.notify_levels(), levels);
    }

    #[test]
    fn a_bulk_change_sets_every_session_or_none() {
        let mut doc = RegistryDoc::new("dev-a");
        for id in ["a", "b", "c"] {
            doc.upsert_chat(&test_chat(id)).unwrap();
        }
        doc.set_chat_notify_level(&ids(&["a", "b", "c"]), NotifyLevel::NeedsYou)
            .unwrap();
        assert_eq!(doc.notify_levels().len(), 3);
        assert!(
            doc.notify_levels()
                .iter()
                .all(|l| l.level == NotifyLevel::NeedsYou)
        );

        // One session that's gone refuses the lot.
        assert!(
            doc.set_chat_notify_level(&ids(&["a", "gone"]), NotifyLevel::Muted)
                .is_err()
        );
        assert!(
            doc.notify_levels()
                .iter()
                .all(|l| l.level == NotifyLevel::NeedsYou)
        );
        assert!(doc.set_chat_notify_level(&[], NotifyLevel::Muted).is_err());
    }

    #[test]
    fn a_deleted_session_drops_out() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&test_chat("c1")).unwrap();
        doc.set_chat_notify_level(&ids(&["c1"]), NotifyLevel::Muted)
            .unwrap();
        doc.delete_chat("c1").unwrap();
        assert!(doc.notify_levels().is_empty());
    }
    #[test]
    fn a_level_syncs_between_two_replicas() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = RegistryDoc::new("laptop");
        let mut desktop = RegistryDoc::new("desktop");
        laptop.upsert_chat(&test_chat("c1")).unwrap();
        laptop.upsert_chat(&test_chat("c2")).unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);

        laptop
            .set_chat_notify_level(&ids(&["c1", "c2"]), NotifyLevel::Muted)
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        assert_eq!(desktop.notify_levels(), laptop.notify_levels());
        assert_eq!(desktop.notify_levels().len(), 2);

        // The other device turns one back to all activity; the later write
        // wins on both.
        desktop
            .set_chat_notify_level(&ids(&["c2"]), NotifyLevel::All)
            .unwrap();
        super::super::tests::server_round(&mut server, &mut seq, &mut [&mut laptop, &mut desktop]);
        let expected = [SessionNotifyLevel {
            session_id: "c1".into(),
            level: NotifyLevel::Muted,
        }];
        assert_eq!(laptop.notify_levels(), expected);
        assert_eq!(desktop.notify_levels(), expected);
    }
}
