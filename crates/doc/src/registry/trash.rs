//! Recently deleted sessions (`halterio_proto::session_trash`): a `trash`
//! row per deleted session, holding a copy of its `chats` row's fields, while
//! the `chats` row itself is tombstoned as a delete always was. Restore
//! writes the copy back and drops the `trash` row; removing for good drops
//! the `trash` row only (the `chats` row is already gone).
//!
//! What an older app does with this: it never reads `trash` rows (the edge
//! accepts any row kind, and a client keeps rows of kinds it doesn't know
//! without reading them), and it sees the `chats` tombstone, so to it the
//! session is deleted. A restore revives the `chats` row with a newer clock,
//! and the session comes back on every device, older ones included.

use super::*;
use halterio_proto::session_trash::{TRASH_KIND, TrashedSession};

/// Fields of the `trash` row.
const ROW: &str = "row";
const DELETED_AT: &str = "deletedAt";
const DELETED_BY: &str = "deletedBy";
const WITH: &str = "withChatId";

impl RegistryDoc {
    /// Move `chat_id` to Recently deleted at `now_ms`; `with` names the
    /// session it goes with (see [`TrashedSession::with_session_id`]).
    /// `false` when there is no such session.
    pub fn trash_chat(
        &mut self,
        chat_id: &str,
        with: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, DocError> {
        let Some(row) = self.overlay_row(KIND_CHATS, chat_id) else {
            return Ok(false);
        };
        let mut copy: serde_json::Map<String, Value> = row.fields.clone().into_iter().collect();
        let mut set = fields([
            (DELETED_AT, json!(now_ms)),
            (DELETED_BY, json!(self.device_id())),
            (WITH, with.map_or(Value::Null, |id| json!(id))),
        ]);
        set.insert(ROW.into(), Value::Object(copy.clone()));
        if !fits_trash_op(chat_id, &set) {
            // The preview is the only field that can be long, and the host
            // writes it again on the next message.
            copy.remove("lastMessagePreview");
            set.insert(ROW.into(), Value::Object(copy));
            if !fits_trash_op(chat_id, &set) {
                return Err(DocError::Schema("The session is too large to keep".into()));
            }
        }
        // Clocks are per device: a row last written by a device whose clock
        // runs ahead must still lose to this delete.
        self.observe_clock(row.max_clock());
        self.write(TRASH_KIND, chat_id, OpKind::Upsert, set);
        self.delete_chat(chat_id)?;
        Ok(true)
    }

    /// Bring `chat_id` back, with the sessions that went with it. Returns
    /// the ids restored; empty when it isn't in Recently deleted.
    pub fn restore_chat(&mut self, chat_id: &str) -> Result<Vec<String>, DocError> {
        let mut restored = Vec::new();
        for (id, row) in self.trash_group(chat_id) {
            let Some(Value::Object(copy)) = row.fields.get(ROW).cloned() else {
                continue;
            };
            if !self.row_exists(KIND_CHATS, &id) {
                // An upsert newer than the tombstone revives the row whole.
                let tomb = self.overlay_row_or_tombstone(KIND_CHATS, &id);
                self.observe_clock(tomb.as_ref().and_then(|t| t.del_hlc.as_deref()));
                self.write(KIND_CHATS, &id, OpKind::Upsert, copy.into_iter().collect());
            }
            self.observe_clock(row.max_clock());
            self.delete_row_ops(&[(TRASH_KIND, id.as_str())]);
            restored.push(id);
        }
        Ok(restored)
    }

    /// Drop `chat_id` and the sessions that went with it from Recently
    /// deleted, for good. Returns the ids removed. A session restored on
    /// another device meanwhile keeps its `chats` row: only the trash goes.
    pub fn forget_trashed(&mut self, chat_id: &str) -> Vec<String> {
        let ids: Vec<String> = self
            .trash_group(chat_id)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        for id in &ids {
            self.delete_row_ops(&[(TRASH_KIND, id.as_str())]);
        }
        ids
    }

    /// Whether `chat_id` is in Recently deleted.
    pub fn is_trashed(&self, chat_id: &str) -> bool {
        self.row_exists(TRASH_KIND, chat_id)
    }

    /// Everything in Recently deleted, newest first.
    pub fn trashed_sessions(&self) -> Vec<TrashedSession> {
        let mut out: Vec<TrashedSession> = self
            .overlay_rows(TRASH_KIND)
            .into_iter()
            .filter_map(|row| trashed_from_row(&row))
            .collect();
        out.sort_by(|a, b| {
            b.deleted_at_ms
                .cmp(&a.deleted_at_ms)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        out
    }

    /// Settings → Storage (IM25): `(session id, device id, cwd)` of each
    /// session in Recently deleted that had a working folder, so its worktree
    /// stays while Restore could still bring the session back.
    pub fn trashed_cwds(&self) -> Vec<(String, String, String)> {
        self.overlay_rows(TRASH_KIND)
            .into_iter()
            .filter_map(|row| {
                let copy = row.fields.get(ROW)?.as_object()?;
                let text = |key: &str| copy.get(key).and_then(Value::as_str).map(str::to_owned);
                let cwd = text("cwd").filter(|cwd| !cwd.is_empty())?;
                Some((row.id.clone(), text("deviceId").unwrap_or_default(), cwd))
            })
            .collect()
    }

    /// `chat_id`'s trash row and those that went with it.
    fn trash_group(&self, chat_id: &str) -> Vec<(String, RegistryRow)> {
        self.overlay_rows(TRASH_KIND)
            .into_iter()
            .filter(|row| {
                row.id == chat_id || row.fields.get(WITH).and_then(Value::as_str) == Some(chat_id)
            })
            .map(|row| (row.id.clone(), row))
            .collect()
    }

    /// Never stamp a write at or before `seen`, a clock another device wrote.
    pub(super) fn observe_clock(&mut self, seen: Option<&str>) {
        let Some(ms) = seen
            .and_then(|hlc| hlc.split('-').next())
            .and_then(|ms| ms.parse::<i64>().ok())
        else {
            return;
        };
        if ms >= self.clock.last_ms {
            self.clock.last_ms = ms + 1;
            self.clock.counter = 0;
        }
    }
}

fn fits_trash_op(chat_id: &str, set: &BTreeMap<String, Value>) -> bool {
    let op = RowOp {
        kind: TRASH_KIND.into(),
        id: chat_id.into(),
        op: OpKind::Upsert,
        set: Some(set.clone()),
        hlc: encode_hlc(0, 0, "x".repeat(128).as_str()),
        clocks: None,
    };
    fits_op_budget(&op)
}

fn trashed_from_row(row: &RegistryRow) -> Option<TrashedSession> {
    let copy = row.fields.get(ROW)?.as_object()?;
    let text = |key: &str| copy.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(TrashedSession {
        session_id: row.id.clone(),
        title: text("title").filter(|title| !title.trim().is_empty()),
        space_id: text("spaceId"),
        device_id: text("deviceId").unwrap_or_default(),
        deleted_at_ms: row.fields.get(DELETED_AT)?.as_i64()?,
        deleted_by: row
            .fields
            .get(DELETED_BY)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        with_session_id: row
            .fields
            .get(WITH)
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, title: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": title, "archived": false,
            "createdAt": "2026-11-14T10:00:00Z", "cwd": "/repo", "branch": "fix",
            "spaceId": "space-1",
        }))
        .unwrap()
    }

    /// Two replicas of one registry room: what one writes, the other gets.
    fn sync(from: &mut RegistryDoc, to: &mut RegistryDoc, seq: &mut u64) {
        let ops: Vec<RowOp> = from
            .take_pushable()
            .into_iter()
            .flat_map(|b| {
                let batch = b.batch.clone();
                from.ack_batch(&batch, 0);
                b.ops
            })
            .collect();
        let mut rows = Vec::new();
        for op in ops {
            let current = to
                .authoritative
                .get(&op.kind)
                .and_then(|m| m.get(&op.id))
                .cloned();
            let (row, _) = apply_op(current.as_ref(), &op);
            if let Some(mut row) = row {
                *seq += 1;
                row.seq = *seq;
                from.put_authoritative(row.clone());
                rows.push(row);
            }
        }
        let _ = to.apply_rows(*seq, rows);
    }

    #[test]
    fn delete_moves_the_session_to_trash_and_restore_brings_it_back_whole() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c", "Fix the build")).unwrap();
        doc.set_chat_snooze("c", Some(9_000)).unwrap();
        assert!(doc.trash_chat("c", None, 1_000).unwrap());
        assert!(
            doc.read_chats().unwrap().is_empty(),
            "lists no longer see it"
        );
        assert!(doc.sidebar_snoozes().is_empty());
        let trash = doc.trashed_sessions();
        assert_eq!(trash.len(), 1);
        assert_eq!(trash[0].title.as_deref(), Some("Fix the build"));
        assert_eq!(trash[0].deleted_by, "dev-a");
        assert_eq!(trash[0].space_id.as_deref(), Some("space-1"));
        // Its worktree is known while Restore could bring it back.
        assert_eq!(
            doc.trashed_cwds(),
            [("c".to_string(), "dev-a".to_string(), "/repo".to_string())]
        );

        assert_eq!(doc.restore_chat("c").unwrap(), ["c"]);
        assert!(doc.trashed_sessions().is_empty());
        assert!(doc.trashed_cwds().is_empty());
        let back = doc.chat("c").unwrap().unwrap();
        assert_eq!(back, chat("c", "Fix the build"));
        assert_eq!(
            doc.sidebar_snoozes().len(),
            1,
            "its snooze comes back with it"
        );
    }

    #[test]
    fn sessions_that_went_with_it_come_back_and_go_with_it() {
        let mut doc = RegistryDoc::new("dev-a");
        for id in ["lead", "helper", "other"] {
            doc.upsert_chat(&chat(id, id)).unwrap();
        }
        doc.trash_chat("lead", None, 1).unwrap();
        doc.trash_chat("helper", Some("lead"), 1).unwrap();
        doc.trash_chat("other", None, 2).unwrap();
        assert_eq!(doc.trashed_sessions().len(), 3);
        let mut restored = doc.restore_chat("lead").unwrap();
        restored.sort();
        assert_eq!(restored, ["helper", "lead"]);
        assert_eq!(doc.read_chats().unwrap().len(), 2);
        assert_eq!(doc.forget_trashed("other"), ["other"]);
        assert!(doc.trashed_sessions().is_empty());
        assert!(doc.chat("other").unwrap().is_none(), "removed for good");
    }

    #[test]
    fn an_older_app_sees_a_deleted_session_until_it_is_restored() {
        let mut new = RegistryDoc::new("dev-new");
        let mut old = RegistryDoc::new("dev-old");
        let mut seq = 0;
        new.upsert_chat(&chat("c", "Kept")).unwrap();
        sync(&mut new, &mut old, &mut seq);
        assert_eq!(old.read_chats().unwrap().len(), 1);

        new.trash_chat("c", None, 1_000).unwrap();
        sync(&mut new, &mut old, &mut seq);
        // An older app reads `chats` only: the session is deleted there,
        // and the `trash` row it doesn't know is kept without effect.
        assert!(old.read_chats().unwrap().is_empty());
        assert!(old.chat("c").unwrap().is_none());
        assert_eq!(old.trashed_sessions().len(), 1, "the row reached it");

        new.restore_chat("c").unwrap();
        sync(&mut new, &mut old, &mut seq);
        assert_eq!(old.chat("c").unwrap(), Some(chat("c", "Kept")));
        assert!(old.trashed_sessions().is_empty());
    }

    #[test]
    fn a_restore_beats_a_delete_from_a_device_whose_clock_runs_ahead() {
        let mut ahead = RegistryDoc::new("dev-ahead");
        let mut here = RegistryDoc::new("dev-here");
        let mut seq = 0;
        ahead.upsert_chat(&chat("c", "Skewed")).unwrap();
        // Its clock is a day ahead of this one.
        ahead.clock.last_ms = RegistryDoc::now_ms() + 86_400_000;
        ahead.trash_chat("c", None, 1).unwrap();
        sync(&mut ahead, &mut here, &mut seq);
        assert!(here.chat("c").unwrap().is_none());
        here.restore_chat("c").unwrap();
        sync(&mut here, &mut ahead, &mut seq);
        assert!(here.chat("c").unwrap().is_some());
        assert!(ahead.chat("c").unwrap().is_some());
        assert!(ahead.trashed_sessions().is_empty());
    }

    #[test]
    fn a_first_command_never_brings_a_deleted_session_back() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c", "Gone")).unwrap();
        doc.trash_chat("c", None, 1).unwrap();
        doc.claim_chat("c", Some("/repo"), None, Utc::now());
        assert!(doc.chat("c").unwrap().is_none());
    }

    #[test]
    fn a_long_preview_is_left_out_rather_than_failing() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c", "Long")).unwrap();
        doc.set_chat_last_message("c", &"x".repeat(16_100), Utc::now())
            .unwrap();
        assert!(doc.trash_chat("c", None, 1).unwrap());
        doc.restore_chat("c").unwrap();
        assert_eq!(doc.chat("c").unwrap().unwrap().last_message_preview, None);
    }
}
