//! Bugs' outcomes (H20, docs/design/hive.md §10) in `preferences` rows:
//! `hive-outcome:<chatId>` holds one [`HiveOutcome`], field by field. Only
//! the bug's host writes it, whole, so per-field LWW never splits one. It is
//! a copy for other devices to show: the host acts on its own file and never
//! reads a command back from here.

use super::*;
use halterio_proto::hive::{HiveOutcome, OUTCOME_PREFIX};

fn outcome_row_id(chat_id: &str) -> Result<String, DocError> {
    // The same check as a bug's own row.
    row_id(chat_id)?;
    Ok(format!("{OUTCOME_PREFIX}{chat_id}"))
}

fn read(row: &RegistryRow, chat_id: &str) -> Option<HiveOutcome> {
    let mut fields: serde_json::Map<String, Value> = row.fields.clone().into_iter().collect();
    fields.insert("sessionId".into(), json!(chat_id));
    match serde_json::from_value(Value::Object(fields)) {
        Ok(outcome) => Some(outcome),
        Err(error) => {
            tracing::warn!(row = %row.id, %error, "skipping a malformed outcome row");
            None
        }
    }
}

impl RegistryDoc {
    /// The outcomes of the bugs in the Hive.
    pub fn hive_outcomes(&self) -> Vec<HiveOutcome> {
        let bugs = self.hive_bugs();
        let mut outcomes: Vec<HiveOutcome> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(|row| {
                let chat_id = row.id.strip_prefix(OUTCOME_PREFIX)?;
                halterio_proto::hive::bug(&bugs, chat_id)?;
                read(row, chat_id)
            })
            .collect();
        outcomes.sort_by(|a, b| a.session_id.cmp(&b.session_id));
        outcomes
    }

    /// Write `outcome` whole. Nothing is written when the row already says
    /// it. True when it wrote.
    pub fn put_hive_outcome(&mut self, outcome: &HiveOutcome) -> Result<bool, DocError> {
        let id = outcome_row_id(&outcome.session_id)?;
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        if row
            .as_ref()
            .and_then(|row| read(row, &outcome.session_id))
            .is_some_and(|current| current == *outcome)
        {
            return Ok(false);
        }
        let Value::Object(mut set) =
            serde_json::to_value(outcome).map_err(|e| DocError::Schema(e.to_string()))?
        else {
            return Err(DocError::Schema("An outcome must be an object".into()));
        };
        set.remove("sessionId");
        self.observe_clock(row.as_ref().and_then(|row| row.max_clock()));
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            set.into_iter().collect(),
        );
        Ok(true)
    }

    /// Drop `chat_id`'s outcome row. True when there was one.
    pub fn clear_hive_outcome(&mut self, chat_id: &str) -> bool {
        let Ok(id) = outcome_row_id(chat_id) else {
            return false;
        };
        let there = self.row_exists(KIND_PREFERENCES, &id);
        if there {
            self.delete_row_ops(&[(KIND_PREFERENCES, id.as_str())]);
        }
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::hive::{Better, MeasureEvery, OutcomeProposal, OutcomeStatus};

    #[test]
    fn an_outcome_is_shown_while_its_bug_is_in_the_hive() {
        let mut doc = RegistryDoc::new("dev-a");
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut outcome = OutcomeProposal {
            title: "Flaky failures a week".into(),
            unit: Some("%".into()),
            better: Better::Lower,
            command: "flaky".into(),
            every: MeasureEvery::Day,
            timeout_secs: None,
            why: None,
            target: Some(2.5),
            weekly_turns: None,
        }
        .validate()
        .unwrap()
        .into_outcome("c1", "o1".into(), now);
        assert!(doc.put_hive_outcome(&outcome).unwrap());
        assert!(doc.hive_outcomes().is_empty(), "not a bug");
        doc.set_hive_bug("c1", Species::Ant, &[], &[], now).unwrap();
        assert_eq!(doc.hive_outcomes(), [outcome.clone()]);
        assert!(!doc.put_hive_outcome(&outcome).unwrap(), "already there");

        outcome.status = OutcomeStatus::Active;
        outcome.target = Some(3.0);
        outcome.record(4.25, now);
        assert!(doc.put_hive_outcome(&outcome).unwrap());
        // A field that went back to none is cleared, not kept.
        outcome.target = None;
        outcome.unit = None;
        assert!(doc.put_hive_outcome(&outcome).unwrap());
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_outcomes(), [outcome.clone()]);

        assert!(doc.clear_hive_outcome("c1") && !doc.clear_hive_outcome("c1"));
        assert!(doc.hive_outcomes().is_empty());
        doc.put_hive_outcome(&outcome).unwrap();
        doc.remove_hive_bug("c1").unwrap();
        assert!(doc.hive_outcomes().is_empty(), "it goes with the bug");
    }

    /// The host writes its row again whenever it isn't what its file says, so
    /// a number has to come back from the relay exactly as it went.
    #[test]
    fn a_measurement_survives_its_trip_as_json() {
        // Some of these come back one bit off without `float_roundtrip`.
        for value in [90.33333333333333_f64, 1.0 / 3.0, 7.0 / 3.0 * 1e-9, 123_456.789_012_345_67] {
            let text = serde_json::to_string(&value).unwrap();
            assert_eq!(serde_json::from_str::<f64>(&text).unwrap(), value, "{text}");
        }
        for n in 1..2_000_u32 {
            let value = f64::from(n) * 100.0 / 7.0;
            let text = serde_json::to_string(&value).unwrap();
            assert_eq!(serde_json::from_str::<f64>(&text).unwrap(), value, "{text}");
        }
    }
}
