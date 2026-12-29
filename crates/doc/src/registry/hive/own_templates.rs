//! The person's own templates (H18, docs/design/hive.md §4) in `preferences`
//! rows, `hive-template:<id>`, one [`OwnTemplate`] each. Any device writes
//! them; saving again under the same id replaces it.

use super::*;
use halterio_proto::hive::own_templates::{
    MAX_OWN_TEMPLATES, OWN_TEMPLATE_PREFIX, OwnTemplate, valid_own_id,
};

fn read(row: &RegistryRow) -> Option<OwnTemplate> {
    let id = row.id.strip_prefix(OWN_TEMPLATE_PREFIX)?;
    let mut fields: serde_json::Map<String, Value> = row.fields.clone().into_iter().collect();
    fields.insert("id".into(), json!(id));
    serde_json::from_value::<OwnTemplate>(Value::Object(fields))
        .ok()?
        .validate()
        .ok()
}

impl RegistryDoc {
    /// The person's templates, the oldest first.
    pub fn hive_own_templates(&self) -> Vec<OwnTemplate> {
        let mut templates: Vec<OwnTemplate> = self
            .overlay_rows(KIND_PREFERENCES)
            .iter()
            .filter_map(read)
            .collect();
        templates.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        templates
    }

    pub fn hive_own_template(&self, id: &str) -> Option<OwnTemplate> {
        if !valid_own_id(id) {
            return None;
        }
        read(&self.overlay_row(KIND_PREFERENCES, &format!("{OWN_TEMPLATE_PREFIX}{id}"))?)
    }

    /// Keep `template`, in place of the one with its id. One saved again
    /// keeps its place in the list.
    pub fn save_hive_template(&mut self, template: &OwnTemplate) -> Result<(), DocError> {
        let mut template = template.validate().map_err(DocError::Schema)?;
        let kept = self.hive_own_templates();
        match kept.iter().find(|kept| kept.id == template.id) {
            Some(before) => template.created_at = before.created_at,
            None if kept.len() >= MAX_OWN_TEMPLATES => {
                return Err(DocError::Schema(format!(
                    "You have {MAX_OWN_TEMPLATES} templates. Remove one first."
                )));
            }
            None => {}
        }
        let Value::Object(mut set) =
            serde_json::to_value(&template).map_err(|e| DocError::Schema(e.to_string()))?
        else {
            return Err(DocError::Schema("A template must be an object".into()));
        };
        set.remove("id");
        let id = format!("{OWN_TEMPLATE_PREFIX}{}", template.id);
        let row = self.overlay_row(KIND_PREFERENCES, &id);
        self.observe_clock(row.as_ref().and_then(|row| row.max_clock()));
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            set.into_iter().collect(),
        );
        Ok(())
    }

    /// Remove a template. Bugs made from it stay as they are.
    pub fn remove_hive_template(&mut self, id: &str) -> Result<(), DocError> {
        if !valid_own_id(id) {
            return Err(DocError::Schema("Invalid template".into()));
        }
        let id = format!("{OWN_TEMPLATE_PREFIX}{id}");
        if self.row_exists(KIND_PREFERENCES, &id) {
            self.delete_row_ops(&[(KIND_PREFERENCES, id.as_str())]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(id: &str, seconds: i64) -> OwnTemplate {
        OwnTemplate {
            id: id.into(),
            name: "Shop keeper".into(),
            description: String::new(),
            purpose: "Keep the shop green".into(),
            rules: vec!["Never push.".into()],
            crew: Vec::new(),
            created_at: DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap(),
        }
    }

    #[test]
    fn templates_are_kept_replaced_and_removed() {
        let mut doc = RegistryDoc::new("dev-a");
        doc.save_hive_template(&template("my-b", 5)).unwrap();
        doc.save_hive_template(&template("my-a", 9)).unwrap();
        assert!(doc.save_hive_template(&template("qa-tester", 0)).is_err());
        let ids = |doc: &RegistryDoc| -> Vec<String> {
            doc.hive_own_templates().into_iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(&doc), ["my-b", "my-a"]);

        let mut renamed = template("my-b", 99);
        renamed.name = "Till".into();
        doc.save_hive_template(&renamed).unwrap();
        assert_eq!(ids(&doc), ["my-b", "my-a"], "it keeps its place");
        assert_eq!(doc.hive_own_template("my-b").unwrap().name, "Till");
        let again = RegistryDoc::from_bytes(&doc.to_bytes().unwrap(), "dev-a").unwrap();
        assert_eq!(again.hive_own_templates(), doc.hive_own_templates());

        doc.remove_hive_template("my-b").unwrap();
        doc.remove_hive_template("my-b").unwrap();
        assert_eq!(doc.hive_own_template("my-b"), None);
        assert_eq!(ids(&doc), ["my-a"]);
        for n in 0..MAX_OWN_TEMPLATES - 1 {
            doc.save_hive_template(&template(&format!("my-{n}"), 10)).unwrap();
        }
        assert!(doc.save_hive_template(&template("my-more", 0)).is_err());
        doc.save_hive_template(&template("my-a", 0)).unwrap();
    }
}
