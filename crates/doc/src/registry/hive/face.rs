//! The colour a person picked for a bug's face (H18): the `hue` field of its
//! `hive:<chatId>` row, whole degrees; -1, or no field, is the species' own.
//!
//! `setHiveBug` may carry it; a call that doesn't leaves it alone, so an
//! older app editing the bug keeps the colour.

use super::*;
use halterio_proto::hive::clean_hue;

pub(super) fn read(row: &RegistryRow) -> Option<u16> {
    clean_hue(row.fields.get("hue")?.as_i64()?)
}

impl RegistryDoc {
    /// Wear `hue`, or the species' own with anything that isn't one. Only
    /// this field is written. Refused for a session that isn't in the Hive.
    pub fn set_hive_hue(&mut self, chat_id: &str, hue: i64) -> Result<(), DocError> {
        let id = row_id(chat_id)?;
        let Some(row) = self
            .overlay_row(KIND_PREFERENCES, &id)
            .filter(|row| parse(row, chat_id).is_some())
        else {
            return Err(DocError::Schema("That session isn’t in the Hive".into()));
        };
        self.observe_clock(row.max_clock());
        let hue = clean_hue(hue).map_or(-1, i64::from);
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("hue", json!(hue))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_outlives_an_edit_and_goes_with_the_bug() {
        let mut doc = RegistryDoc::new("dev-a");
        let now = Utc::now();
        assert!(doc.set_hive_hue("c1", 228).is_err(), "not a bug yet");
        doc.set_hive_bug("c1", Species::Mantis, &[], &[], now).unwrap();
        assert_eq!(doc.hive_bugs()[0].hue, None);
        doc.set_hive_hue("c1", 228).unwrap();
        doc.set_hive_bug("c1", Species::Moth, &[], &[], now).unwrap();
        assert_eq!(doc.hive_bugs()[0].hue, Some(228));
        doc.set_hive_hue("c1", -1).unwrap();
        assert_eq!(doc.hive_bugs()[0].hue, None, "the species' own again");
        doc.set_hive_hue("c1", 0).unwrap();
        assert_eq!(doc.hive_bugs()[0].hue, Some(0));
        doc.remove_hive_bug("c1").unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], now).unwrap();
        assert_eq!(doc.hive_bugs()[0].hue, None, "a new bug");
    }
}
