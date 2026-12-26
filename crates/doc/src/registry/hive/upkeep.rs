//! Upkeep for a bug (H14): `tidyNotes` in its `hive:<chatId>` row, whether
//! its host shortens `NOTES.md` some nights. Absent or `false` is off: no bug
//! spends the person's plan on it until they turn it on for that bug.
//! Joining the Hive again starts a new bug with it off (`set_hive_bug`).

use super::*;

impl RegistryDoc {
    /// Turn tidying `chat_id`'s notes on or off. Only this field is written,
    /// so another device's edit of the face or projects and this switch don't
    /// undo each other. Refused for a session that isn't in the Hive.
    pub fn set_hive_tidy_notes(&mut self, chat_id: &str, on: bool) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(row) = self
            .overlay_row(KIND_PREFERENCES, &id)
            .filter(|row| parse(row, chat_id).is_some())
        else {
            return Err(DocError::Schema("That session isn’t in the Hive".into()));
        };
        self.observe_clock(row.max_clock());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("tidyNotes", json!(on))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev-a", "title": "t", "archived": false,
            "spaceId": "own", "createdAt": "2026-10-30T00:00:00Z",
        }))
        .unwrap()
    }

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    #[test]
    fn tidying_is_off_until_turned_on_and_a_new_bug_starts_without_it() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c1")).unwrap();
        assert!(doc.set_hive_tidy_notes("c1", true).is_err(), "not a bug yet");
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(!doc.hive_bugs()[0].tidy_notes, "off for a new bug");

        doc.set_hive_tidy_notes("c1", true).unwrap();
        let bug = doc.hive_bugs().remove(0);
        assert!(bug.tidy_notes);
        // Only its own field: the rest of the row is as it was.
        let row = doc
            .overlay_row(KIND_PREFERENCES, "hive:c1")
            .unwrap();
        assert_eq!(row.fields["species"], "ant");
        assert_eq!(row.fields["pullRequestNews"], true);
        // An edit of the bug (a new face) keeps it.
        doc.set_hive_bug("c1", Species::Bee, &[], &[], at(9))
            .unwrap();
        assert!(doc.hive_bugs()[0].tidy_notes);
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert!(again.hive_bugs()[0].tidy_notes);

        doc.set_hive_tidy_notes("c1", false).unwrap();
        assert!(!doc.hive_bugs()[0].tidy_notes);

        // Out of the Hive: refused. Joining again is a new bug, with it off.
        doc.set_hive_tidy_notes("c1", true).unwrap();
        doc.remove_hive_bug("c1").unwrap();
        assert!(doc.set_hive_tidy_notes("c1", true).is_err(), "out of the Hive");
        doc.set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert!(!doc.hive_bugs()[0].tidy_notes);
        assert!(doc.set_hive_tidy_notes("bad id", true).is_err());
    }

    #[test]
    fn another_devices_edit_of_the_bug_keeps_the_switch() {
        let mut server = HashMap::new();
        let mut seq = 0;
        let mut laptop = RegistryDoc::new("laptop");
        let mut desktop = RegistryDoc::new("desktop");
        laptop.upsert_chat(&chat("c1")).unwrap();
        laptop
            .set_hive_bug("c1", Species::Firefly, &[], &[], at(0))
            .unwrap();
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );

        desktop.set_hive_tidy_notes("c1", true).unwrap();
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );
        assert!(laptop.hive_bugs()[0].tidy_notes);

        laptop
            .set_hive_bug("c1", Species::Moth, &[], &[], at(5))
            .unwrap();
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );
        for doc in [&laptop, &desktop] {
            let bug = &doc.hive_bugs()[0];
            assert_eq!(bug.species, Species::Moth);
            assert!(bug.tidy_notes);
        }
    }
}
