//! What a bug is for (H6): the `purpose` field of its `hive:<chatId>` row,
//! one line ([`halterio_proto::hive::clean_purpose`]), `""` for none.
//!
//! `setHiveBug` may carry it (the dialog's "What is it for?"); a call that
//! doesn't leaves it alone, so an older app editing the bug never wipes it.
//! The bug's own Halterio server writes it with `setHivePurpose` when the
//! lead saves what it is for. Joining the Hive again starts a new bug
//! without one (`set_hive_bug`).

use super::*;
use halterio_proto::hive::clean_purpose;

impl RegistryDoc {
    /// Say what `chat_id`'s bug is for; blank clears it. Only this field is
    /// written, so another device's edit of the face or projects and this
    /// don't undo each other. Refused for a session that isn't in the Hive.
    pub fn set_hive_purpose(&mut self, chat_id: &str, purpose: &str) -> Result<(), DocError> {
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
            fields([("purpose", json!(clean_purpose(purpose).unwrap_or_default()))]),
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
    fn a_purpose_is_kept_by_edits_and_cleared_by_joining_again() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c1")).unwrap();
        assert!(
            doc.set_hive_purpose("c1", "Keep checkout green").is_err(),
            "not a bug yet"
        );
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert_eq!(doc.hive_bugs()[0].purpose, None, "a new bug has none");

        doc.set_hive_purpose("c1", "  “Keep checkout\ngreen” ")
            .unwrap();
        assert_eq!(
            doc.hive_bugs()[0].purpose.as_deref(),
            Some("Keep checkout green")
        );
        // An edit that doesn't name it (an older app, a new face) keeps it.
        doc.set_hive_bug("c1", Species::Bee, &[], &[], at(9))
            .unwrap();
        let bug = doc.hive_bugs().remove(0);
        assert_eq!(bug.species, Species::Bee);
        assert_eq!(bug.purpose.as_deref(), Some("Keep checkout green"));
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_bugs(), [bug]);

        // Blank clears it.
        doc.set_hive_purpose("c1", "  ").unwrap();
        assert_eq!(doc.hive_bugs()[0].purpose, None);

        // Out of the Hive: refused. Joining again is a new bug, without one.
        doc.set_hive_purpose("c1", "Ship refunds").unwrap();
        doc.remove_hive_bug("c1").unwrap();
        assert!(doc.set_hive_purpose("c1", "x").is_err(), "out of the Hive");
        doc.set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert_eq!(doc.hive_bugs()[0].purpose, None);
        assert!(doc.set_hive_purpose("bad id", "x").is_err());
    }

    #[test]
    fn a_purpose_syncs_and_another_devices_edit_keeps_it() {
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

        desktop.set_hive_purpose("c1", "Ship refunds").unwrap();
        crate::registry::tests::server_round(
            &mut server,
            &mut seq,
            &mut [&mut laptop, &mut desktop],
        );
        assert_eq!(
            laptop.hive_bugs()[0].purpose.as_deref(),
            Some("Ship refunds")
        );

        // The laptop changes the face: the purpose the desktop set stays.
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
            assert_eq!(bug.purpose.as_deref(), Some("Ship refunds"));
        }
    }
}
