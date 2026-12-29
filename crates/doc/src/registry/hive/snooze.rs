//! "Needs you" lines the person put off or let go (H19): the `needsSnoozed`
//! field of a bug's `hive:<chatId>` row, a list of
//! [`halterio_proto::hive::NeedSnooze`]. Any device writes it; the bug's host
//! writes only `needs`, so the two never undo each other. Two devices putting
//! off two lines at the same moment keep the later one's list: the other line
//! simply still asks.

use super::*;
use halterio_proto::hive::{NeedSnooze, clean_snoozed, need_key};

pub(super) fn read(row: &RegistryRow) -> Vec<NeedSnooze> {
    row.fields
        .get("needsSnoozed")
        .and_then(Value::as_array)
        .map(|snoozed| {
            snoozed
                .iter()
                .filter_map(|snooze| serde_json::from_value(snooze.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// What [`RegistryDoc::snooze_hive_need`] does with a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedPutOff {
    /// Until this time, Unix ms.
    Until(i64),
    /// Until its words change.
    LetGo,
    /// Not at all: it asks again now.
    Restore,
}

impl RegistryDoc {
    /// Put off `item`, one of `chat_id`'s "Needs you" lines, let it go, or
    /// bring it back. Refused for a line the bug no longer lists.
    pub fn snooze_hive_need(
        &mut self,
        chat_id: &str,
        item: &str,
        put_off: NeedPutOff,
        now: DateTime<Utc>,
    ) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(needs) = self
            .hive_needs()
            .into_iter()
            .find(|needs| needs.session_id == chat_id)
        else {
            return Err(DocError::Schema("That line is gone from the list".into()));
        };
        let key = need_key(item);
        if !needs.items.iter().any(|item| need_key(item) == key) {
            return Err(DocError::Schema("That line is gone from the list".into()));
        }
        let mut snoozed = needs.snoozed;
        snoozed.retain(|snooze| snooze.item != key);
        match put_off {
            NeedPutOff::Until(until) => snoozed.push(NeedSnooze {
                item: key,
                until_ms: Some(until),
            }),
            NeedPutOff::LetGo => snoozed.push(NeedSnooze {
                item: key,
                until_ms: None,
            }),
            NeedPutOff::Restore => {}
        }
        let snoozed = clean_snoozed(&snoozed, &needs.items, now.timestamp_millis());
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        self.observe_clock(row.as_ref().and_then(|row| row.max_clock()));
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("needsSnoozed", json!(snoozed))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::open_needs;

    #[test]
    fn a_line_is_put_off_let_go_and_brought_back() {
        let mut doc = RegistryDoc::new("dev-a");
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let ms = now.timestamp_millis();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], now).unwrap();
        assert!(doc.snooze_hive_need("c1", "Merge #4", NeedPutOff::LetGo, now).is_err());
        let items = ["Merge #4".to_owned(), "Which? [A | B]".to_owned()];
        doc.set_hive_needs("c1", &items, now).unwrap();
        doc.snooze_hive_need("c1", "Which? [A | B]", NeedPutOff::Until(ms + 60), now)
            .unwrap();
        doc.snooze_hive_need("c1", "merge #4", NeedPutOff::LetGo, now).unwrap();
        assert!(open_needs(&doc.hive_needs(), "c1", ms).is_empty());
        assert_eq!(open_needs(&doc.hive_needs(), "c1", ms + 60), ["Which? [A | B]"]);
        assert_eq!(doc.hive_needs()[0].items, items, "the lines themselves stay");
        doc.snooze_hive_need("c1", "Merge #4", NeedPutOff::Restore, now).unwrap();
        assert_eq!(open_needs(&doc.hive_needs(), "c1", ms), ["Merge #4"]);
        assert!(doc.snooze_hive_need("c1", "Gone", NeedPutOff::LetGo, now).is_err());

        // The host rewriting its lines leaves what is still listed put off,
        // and what left the list is forgotten: listed again, it asks.
        doc.set_hive_needs("c1", &items[1..], now).unwrap();
        assert!(open_needs(&doc.hive_needs(), "c1", ms).is_empty());
        doc.set_hive_needs("c1", &["Other".into()], now).unwrap();
        doc.snooze_hive_need("c1", "Other", NeedPutOff::LetGo, now).unwrap();
        doc.set_hive_needs("c1", &items[1..], now).unwrap();
        assert_eq!(open_needs(&doc.hive_needs(), "c1", ms), ["Which? [A | B]"]);

        doc.remove_hive_bug("c1").unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], now).unwrap();
        doc.set_hive_needs("c1", &["Other".into()], now).unwrap();
        assert_eq!(open_needs(&doc.hive_needs(), "c1", ms), ["Other"], "a new bug");
    }
}
