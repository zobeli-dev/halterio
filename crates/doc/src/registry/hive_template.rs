//! The template a bug was made from (H7, docs/design/hive.md §4): the
//! `template` and `templateTz` fields of its `hive:<chatId>` row. A birth
//! fact, written once by the New bug dialog's `setHiveBug` and never
//! overwritten: an Edit can't change it and joining the Hive again keeps it.
//! The bug's host reads it the first time it makes the home
//! (`halterio_engine::hive_template`). Clients get the id with the bug
//! ([`halterio_proto::hive::HiveBug::template`]): they offer the template's
//! first jobs with the bug's first message (H18).

use super::*;
use halterio_proto::hive::HIVE_PREFIX;
use halterio_proto::hive::templates::valid_id;

/// How long a stored time zone may be.
const TZ_CHARS: usize = 64;

fn member(row: &RegistryRow) -> bool {
    row.fields.get("member").and_then(Value::as_bool) == Some(true)
}

/// The template a bug's row names, when it can be one's id.
pub(super) fn read_id(row: &RegistryRow) -> Option<String> {
    row.fields
        .get("template")
        .and_then(Value::as_str)
        .filter(|id| valid_id(id))
        .map(str::to_owned)
}

impl RegistryDoc {
    /// Say which template `chat_id`'s bug was made from, and the time zone
    /// of the computer that made it. Only these two fields are written, and
    /// only when the row has no template yet. Refused for a session that
    /// isn't in the Hive, or an id that can't be one. True when it wrote.
    pub fn set_hive_template(
        &mut self,
        chat_id: &str,
        template: &str,
        tz: Option<&str>,
    ) -> Result<bool, DocError> {
        let template = template.trim();
        if !valid_id(template) {
            return Err(DocError::Schema("Invalid template".into()));
        }
        let id = format!("{HIVE_PREFIX}{chat_id}");
        let Some(row) = self
            .overlay_row(KIND_PREFERENCES, &id)
            .filter(|row| !chat_id.is_empty() && member(row))
        else {
            return Err(DocError::Schema("That session isn’t in the Hive".into()));
        };
        if row
            .fields
            .get("template")
            .and_then(Value::as_str)
            .is_some_and(|kept| !kept.is_empty())
        {
            return Ok(false);
        }
        let tz = tz
            .map(str::trim)
            .filter(|tz| !tz.is_empty() && tz.chars().count() <= TZ_CHARS)
            .unwrap_or_default();
        self.observe_clock(row.max_clock());
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("template", json!(template)), ("templateTz", json!(tz))]),
        );
        Ok(true)
    }

    /// The template `chat_id`'s bug was made from, with the time zone it
    /// was made in when one was given. `None` for a bug made without one, or
    /// a session that isn't in the Hive.
    pub fn hive_template(&self, chat_id: &str) -> Option<(String, Option<String>)> {
        let row = self.overlay_row(KIND_PREFERENCES, &format!("{HIVE_PREFIX}{chat_id}"))?;
        if !member(&row) {
            return None;
        }
        let template = read_id(&row)?;
        let tz = row
            .fields
            .get("templateTz")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|tz| !tz.is_empty())
            .map(str::to_owned);
        Some((template, tz))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::Species;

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
    fn a_template_is_written_once_and_kept() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c1")).unwrap();
        assert!(
            doc.set_hive_template("c1", "pull-request-review", None)
                .is_err(),
            "not a bug yet"
        );
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert_eq!(doc.hive_template("c1"), None, "a bug without one");
        assert!(doc.set_hive_template("c1", "Not An Id", None).is_err());

        assert!(
            doc.set_hive_template("c1", " pull-request-review ", Some("Europe/Zurich"))
                .unwrap()
        );
        let made = Some((
            "pull-request-review".to_owned(),
            Some("Europe/Zurich".to_owned()),
        ));
        assert_eq!(doc.hive_template("c1"), made);
        // A second one, from anywhere, doesn't replace it.
        assert!(
            !doc.set_hive_template("c1", "ci-failures", Some("UTC"))
                .unwrap()
        );
        assert_eq!(doc.hive_template("c1"), made);

        // An Edit (a new face) keeps it, and so does a round trip.
        doc.set_hive_bug("c1", Species::Bee, &[], &[], at(9))
            .unwrap();
        assert_eq!(doc.hive_template("c1"), made);
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_template("c1"), made);
        // The row a client reads is the same bug as before.
        assert_eq!(doc.hive_bugs()[0].species, Species::Bee);

        // Out of the Hive there is none; joining again keeps the birth fact.
        doc.remove_hive_bug("c1").unwrap();
        assert_eq!(doc.hive_template("c1"), None);
        assert!(doc.set_hive_template("c1", "ci-failures", None).is_err());
        doc.set_hive_bug("c1", Species::Moth, &[], &[], at(30))
            .unwrap();
        assert_eq!(doc.hive_template("c1"), made);
    }

    #[test]
    fn a_template_without_a_time_zone_reads_as_none() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.upsert_chat(&chat("c1")).unwrap();
        doc.set_hive_bug("c1", Species::Ant, &[], &[], at(0))
            .unwrap();
        assert!(
            doc.set_hive_template("c1", "morning-summary", Some(&"x".repeat(65)))
                .unwrap()
        );
        assert_eq!(
            doc.hive_template("c1"),
            Some(("morning-summary".to_owned(), None))
        );
    }
}
