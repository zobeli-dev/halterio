//! A bug's other conversations (H13, docs/design/hive.md §9) in
//! `preferences` rows: `hive-thread:<chatId>` holds `bugId` and `createdAt`.
//!
//! One row per conversation, written once when it is made and never taken
//! back: a conversation is a conversation of its bug for life (it settles
//! and is deleted like any session). LWW like the `hive:` rows, any device
//! may write one, and the prefix doesn't start with `hive:`, so a build
//! before H13 reads none of them. Whether the bug is in the Hive isn't
//! checked when reading: a view lists the conversations of bugs it lists, so
//! a bug taken out of the Hive and put back finds its conversations again.

use super::hive_crew::named;
use super::*;
use halterio_proto::hive::{
    HIVE_PREFIX, HIVE_THREAD_PREFIX, HiveThread, bug as hive_bug, valid_thread_id,
};

fn row_id(chat_id: &str) -> Result<String, DocError> {
    let id = format!("{HIVE_THREAD_PREFIX}{chat_id}");
    if !valid_id(chat_id) || id.len() > 256 {
        return Err(DocError::Schema("Invalid session ID".into()));
    }
    Ok(id)
}

/// An id a `hive:` row would take too.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() + HIVE_PREFIX.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
}

fn parse(row: &RegistryRow, chat_id: &str) -> Option<HiveThread> {
    let bug_id = row.fields.get("bugId")?.as_str()?;
    // Its id names its digest's file in the bug's home: nothing else is one.
    if !valid_thread_id(chat_id) || !valid_id(bug_id) || bug_id == chat_id {
        return None;
    }
    let created_at = row
        .fields
        .get("createdAt")
        .and_then(Value::as_str)
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.with_timezone(&Utc))?;
    Some(HiveThread {
        session_id: chat_id.to_owned(),
        bug_id: bug_id.to_owned(),
        created_at,
    })
}

fn refused<T>(why: impl Into<String>) -> Result<T, CrewError> {
    Err(CrewError::Refused(why.into()))
}

impl RegistryDoc {
    /// Every conversation of every bug, the oldest first. A session that is
    /// a bug in the Hive itself is no conversation, whatever its row says:
    /// the row is for life, and a former conversation can join the Hive
    /// while its bug is out of it.
    pub fn hive_threads(&self) -> Vec<HiveThread> {
        let bugs = self.hive_bugs();
        let mut threads: Vec<HiveThread> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| parse(row, row.id.strip_prefix(HIVE_THREAD_PREFIX)?))
            .filter(|thread| hive_bug(&bugs, &thread.session_id).is_none())
            .collect();
        threads.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        threads
    }

    /// The conversation `chat_id` is, when it is one (of any bug) and isn't
    /// a bug itself ([`Self::hive_threads`]).
    pub fn hive_thread(&self, chat_id: &str) -> Option<HiveThread> {
        let id = row_id(chat_id).ok()?;
        let thread = parse(&self.overlay_row(KIND_PREFERENCES, &id)?, chat_id)?;
        hive_bug(&self.hive_bugs(), chat_id)
            .is_none()
            .then_some(thread)
    }

    /// Make `chat_id` a conversation of the bug `bug_id`. `Ok(false)` when it
    /// already is one of that bug's. A session this registry doesn't hold (a
    /// paired computer's, or one made a moment ago there) may be one: the
    /// view that sends this knows it.
    pub fn set_hive_thread(
        &mut self,
        chat_id: &str,
        bug_id: &str,
        now: DateTime<Utc>,
    ) -> Result<bool, CrewError> {
        let id = row_id(chat_id)?;
        if !valid_thread_id(chat_id) {
            return Err(DocError::Schema("Invalid session ID".into()).into());
        }
        let bugs = self.hive_bugs();
        if !valid_id(bug_id) || hive_bug(&bugs, bug_id).is_none() || self.chat_deleted(bug_id) {
            return refused("That bug isn’t in the Hive.");
        }
        if chat_id == bug_id {
            return refused("A bug can’t be a conversation of itself.");
        }
        let chat = self.chat(chat_id)?;
        let name = chat
            .as_ref()
            .map_or_else(|| "That session".to_owned(), named);
        if chat
            .as_ref()
            .is_some_and(|chat| chat.parent_chat_id.is_some())
        {
            return refused(format!(
                "{name} is a side chat, so it can’t be a conversation of a bug."
            ));
        }
        if hive_bug(&bugs, chat_id).is_some() {
            return refused(format!("{name} is a bug in the Hive."));
        }
        // It leads from the bug's home, which is on the bug's computer.
        if let (Some(chat), Some(bug)) = (chat.as_ref(), self.chat(bug_id)?)
            && chat.device_id != bug.device_id
        {
            return refused(format!(
                "{name} is on another computer than {}, so it can’t be one of its conversations.",
                named(&bug)
            ));
        }
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        if let Some(thread) = row.as_ref().and_then(|row| parse(row, chat_id)) {
            if thread.bug_id == bug_id {
                return Ok(false);
            }
            let other = self
                .chat(&thread.bug_id)?
                .map_or_else(|| "another bug".to_owned(), |chat| named(&chat));
            return refused(format!("{name} is already a conversation of {other}."));
        }
        let seen = row.and_then(|row| row.max_clock().map(str::to_owned));
        self.observe_clock(seen.as_deref());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([
                ("bugId", json!(bug_id)),
                ("createdAt", json!(now.to_rfc3339())),
            ]),
        );
        Ok(true)
    }

    /// The bug in the Hive `chat_id` is a conversation of, with that bug's
    /// name in a sentence, for a refusal. `None` for a session that isn't
    /// one, or whose bug left the Hive.
    pub(super) fn thread_of_member(&self, chat_id: &str) -> Option<(String, String)> {
        let thread = self.hive_thread(chat_id)?;
        hive_bug(&self.hive_bugs(), &thread.bug_id)?;
        // Its bug deleted (for good or to Recently deleted): a plain session.
        if self.chat_deleted(&thread.bug_id) {
            return None;
        }
        let name = self
            .chat(&thread.bug_id)
            .ok()
            .flatten()
            .map_or_else(|| "a bug".to_owned(), |chat| named(&chat));
        Some((thread.bug_id, name))
    }

    /// Whether `chat_id`'s session was deleted here: its `chats` row is a
    /// tombstone (in Recently deleted or gone for good).
    fn chat_deleted(&self, chat_id: &str) -> bool {
        self.overlay_row_or_tombstone(KIND_CHATS, chat_id)
            .is_some_and(|row| row.deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::Species;

    fn chat(id: &str, title: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": title, "archived": false,
            "spaceId": "app", "parentChatId": parent,
            "createdAt": "2026-11-24T00:00:00Z",
        }))
        .unwrap()
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn refusal(result: Result<bool, CrewError>) -> String {
        match result {
            Err(CrewError::Refused(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    /// Two bugs, Checkout and Billing, and sessions around them.
    fn hive() -> RegistryDoc {
        let mut doc = RegistryDoc::new("dev-a");
        for (id, title) in [
            ("bug", "Checkout"),
            ("other-bug", "Billing"),
            ("t1", "Morning check"),
            ("t2", "Release notes"),
            ("plain", "Plain"),
        ] {
            doc.upsert_chat(&chat(id, title, None)).unwrap();
        }
        doc.upsert_chat(&chat("side", "Side", Some("plain")))
            .unwrap();
        doc.set_hive_bug("bug", Species::Ant, &[], &[], at(0))
            .unwrap();
        doc.set_hive_bug("other-bug", Species::Bee, &[], &[], at(1))
            .unwrap();
        doc
    }

    #[test]
    fn a_conversation_is_kept_oldest_first_and_keeps_its_day() {
        let mut doc = hive();
        assert!(doc.set_hive_thread("t2", "bug", at(20)).unwrap());
        assert!(doc.set_hive_thread("t1", "bug", at(10)).unwrap());
        assert!(
            !doc.set_hive_thread("t1", "bug", at(99)).unwrap(),
            "the same bug again changes nothing"
        );
        let threads = doc.hive_threads();
        assert_eq!(
            threads,
            [
                HiveThread {
                    session_id: "t1".into(),
                    bug_id: "bug".into(),
                    created_at: at(10),
                },
                HiveThread {
                    session_id: "t2".into(),
                    bug_id: "bug".into(),
                    created_at: at(20),
                },
            ]
        );
        assert_eq!(doc.hive_thread("t1"), Some(threads[0].clone()));
        assert_eq!(doc.hive_thread("plain"), None);
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_threads(), threads);

        // Not a bug, not anything else the registry reads.
        assert_eq!(doc.hive_bugs().len(), 2);
        assert!(doc.goals().is_empty());
        assert!(doc.notify_levels().is_empty());
        assert!(doc.hive_needs().is_empty());
    }

    #[test]
    fn what_can_t_be_a_conversation_is_refused_with_a_sentence() {
        let mut doc = hive();
        assert_eq!(
            refusal(doc.set_hive_thread("t1", "plain", at(0))),
            "That bug isn’t in the Hive."
        );
        assert_eq!(
            refusal(doc.set_hive_thread("bug", "bug", at(0))),
            "A bug can’t be a conversation of itself."
        );
        assert_eq!(
            refusal(doc.set_hive_thread("side", "bug", at(0))),
            "“Side” is a side chat, so it can’t be a conversation of a bug."
        );
        assert_eq!(
            refusal(doc.set_hive_thread("other-bug", "bug", at(0))),
            "“Billing” is a bug in the Hive."
        );
        doc.set_hive_thread("t1", "bug", at(0)).unwrap();
        assert_eq!(
            refusal(doc.set_hive_thread("t1", "other-bug", at(0))),
            "“Morning check” is already a conversation of “Checkout”."
        );
        assert!(matches!(
            doc.set_hive_thread("bad id", "bug", at(0)),
            Err(CrewError::Doc(_))
        ));
        // A session made a moment ago on a paired computer isn't here yet.
        assert!(doc.set_hive_thread("on-a-peer", "bug", at(0)).unwrap());
        assert_eq!(doc.hive_threads().len(), 2);
    }

    #[test]
    fn a_conversation_can_t_become_a_bug_or_join_a_crew() {
        let mut doc = hive();
        doc.set_hive_thread("t1", "bug", at(0)).unwrap();
        match doc.set_hive_bug("t1", Species::Moth, &[], &[], at(5)) {
            Err(DocError::Schema(why)) => assert_eq!(
                why,
                "“Morning check” is a conversation of “Checkout”. It can’t be a bug of its own."
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            refusal(doc.adopt_into_crew("t1", "other-bug", 3)),
            "“Morning check” is a conversation of “Checkout”, so it can’t join a crew."
        );

        // Its bug out of the Hive: it is a plain session again, and may
        // become a bug of its own.
        doc.remove_hive_bug("bug").unwrap();
        doc.set_hive_bug("t1", Species::Moth, &[], &[], at(9))
            .unwrap();

        // Its old bug back in the Hive: a bug is never a conversation, so
        // every reader takes it as the bug it is now.
        doc.set_hive_bug("bug", Species::Ant, &[], &[], at(10))
            .unwrap();
        assert_eq!(doc.hive_thread("t1"), None);
        assert!(doc.hive_threads().is_empty());
        // Out of the Hive again, it is its first bug's conversation.
        doc.remove_hive_bug("t1").unwrap();
        assert_eq!(doc.hive_thread("t1").map(|thread| thread.bug_id), Some("bug".into()));
    }

    #[test]
    fn a_conversation_of_a_deleted_bug_is_a_plain_session() {
        let mut doc = hive();
        doc.set_hive_thread("t1", "bug", at(0)).unwrap();
        // Deleted; its `hive:` row stays a member, as a delete leaves it.
        doc.delete_chat("bug").unwrap();
        assert!(doc.thread_of_member("t1").is_none());
        doc.set_hive_bug("t1", Species::Moth, &[], &[], at(5))
            .unwrap();
        assert_eq!(
            refusal(doc.set_hive_thread("t2", "bug", at(6))),
            "That bug isn’t in the Hive."
        );
    }

    #[test]
    fn a_conversation_is_on_its_bug_s_computer_and_its_id_names_a_file() {
        let mut doc = hive();
        let mut away = chat("away", "Elsewhere", None);
        away.device_id = "dev-b".into();
        doc.upsert_chat(&away).unwrap();
        assert_eq!(
            refusal(doc.set_hive_thread("away", "bug", at(0))),
            "“Elsewhere” is on another computer than “Checkout”, so it can’t be one of its conversations."
        );
        for bad in ["../../other-bug/RULES", "a.b", "a:b"] {
            assert!(
                matches!(doc.set_hive_thread(bad, "bug", at(0)), Err(CrewError::Doc(_))),
                "{bad}"
            );
        }
        // A row with such an id, written by hand, isn't one.
        doc.write(
            KIND_PREFERENCES,
            "hive-thread:../x",
            OpKind::Upsert,
            fields([("bugId", json!("bug")), ("createdAt", json!(at(0).to_rfc3339()))]),
        );
        assert!(doc.hive_threads().is_empty());
        assert!(doc.hive_thread("../x").is_none());
    }

    #[test]
    fn a_crew_session_of_a_conversation_is_released_through_its_bug() {
        let mut doc = hive();
        doc.set_hive_thread("t1", "bug", at(0)).unwrap();
        doc.upsert_chat(&chat("crew", "Changelog draft", Some("t1")))
            .unwrap();
        assert_eq!(
            refusal(doc.release_from_crew("crew", Some("other-bug"))),
            "“Changelog draft” isn’t in your crew."
        );
        assert!(doc.release_from_crew("crew", Some("bug")).unwrap());
        assert!(doc.chat("crew").unwrap().unwrap().parent_chat_id.is_none());

        // Without a bug named, a conversation's crew session is crew too.
        doc.upsert_chat(&chat("crew2", "Second", Some("t1")))
            .unwrap();
        assert!(doc.release_from_crew("crew2", None).unwrap());
        // A plain session's side chat stays with it.
        assert!(doc.release_from_crew("side", None).is_err());
    }

    #[test]
    fn a_conversation_syncs_between_two_replicas() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = hive();
        let mut desktop = RegistryDoc::new("desktop");
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );
        laptop.set_hive_thread("t1", "bug", at(3)).unwrap();
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );
        assert_eq!(desktop.hive_threads(), laptop.hive_threads());
        assert_eq!(desktop.hive_threads().len(), 1);
        assert_eq!(desktop.hive_threads()[0].bug_id, "bug");
    }
}
