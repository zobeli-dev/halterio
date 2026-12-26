//! Mesh switches (docs/design/mesh.md, M3) in `preferences` rows: `mesh`
//! holds `agents`, and `mesh:<deviceId>` holds that device's `takesWork`.
//! Field names can't carry a device id (the edge allows letters and digits
//! only), so each device gets its own row. Every value is LWW on its own, and
//! any device may write them, like a rename.

use super::*;
use halterio_proto::mesh::{MESH_DEVICE_PREFIX, MESH_PREFERENCES_ID, MeshSettings};

impl RegistryDoc {
    pub fn mesh_settings(&self) -> MeshSettings {
        let agents = self
            .overlay_row(KIND_PREFERENCES, MESH_PREFERENCES_ID)
            .and_then(|row| row.fields.get("agents").and_then(Value::as_bool))
            .unwrap_or(true);
        let mut refusing: Vec<String> = self
            .overlay_rows(KIND_PREFERENCES)
            .into_iter()
            .filter(|row| row.fields.get("takesWork").and_then(Value::as_bool) == Some(false))
            .filter_map(|row| row.id.strip_prefix(MESH_DEVICE_PREFIX).map(str::to_owned))
            .collect();
        refusing.sort();
        MeshSettings { agents, refusing }
    }

    /// "Let agents start chats on my other devices".
    pub fn set_mesh_agents(&mut self, on: bool) {
        self.write(
            KIND_PREFERENCES,
            MESH_PREFERENCES_ID,
            OpKind::Upsert,
            fields([("agents", json!(on))]),
        );
    }

    /// `device_id`'s "Take work from agents on other devices".
    pub fn set_mesh_takes_work(&mut self, device_id: &str, on: bool) -> Result<(), DocError> {
        let id = format!("{MESH_DEVICE_PREFIX}{device_id}");
        if device_id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
        {
            return Err(DocError::Schema("Invalid device ID".into()));
        }
        self.write(
            KIND_PREFERENCES,
            &id,
            OpKind::Upsert,
            fields([("takesWork", json!(on))]),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_switches_default_on_and_survive_a_round_trip() {
        let mut doc = RegistryDoc::new("dev-a");
        assert_eq!(doc.mesh_settings(), MeshSettings::default());
        doc.set_mesh_takes_work("dev-b", false).unwrap();
        doc.set_mesh_takes_work("dev-c", false).unwrap();
        doc.set_mesh_takes_work("dev-c", true).unwrap();
        doc.set_mesh_agents(false);
        let settings = doc.mesh_settings();
        assert!(!settings.agents);
        assert_eq!(settings.refusing, ["dev-b"]);
        assert!(settings.takes_work("dev-c"));
        assert!(doc.set_mesh_takes_work("bad id", false).is_err());

        let bytes = doc.to_bytes().unwrap();
        let again = RegistryDoc::from_bytes(&bytes, "dev-a").unwrap();
        assert_eq!(again.mesh_settings(), settings);
    }
}
