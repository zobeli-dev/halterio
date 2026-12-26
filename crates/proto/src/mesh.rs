//! Mesh switches (docs/design/mesh.md, M3): whether agents may start work on
//! the person's other devices. Account-wide, in the synced registry's
//! `preferences` rows, so any device may change them and every engine
//! enforces the same answer.

use serde::{Deserialize, Serialize};

/// The `preferences` row with the account-wide switch.
pub const MESH_PREFERENCES_ID: &str = "mesh";
/// Prefix of the per-device `preferences` rows (`mesh:<deviceId>`).
pub const MESH_DEVICE_PREFIX: &str = "mesh:";

/// What the person allows. Both default to on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshSettings {
    /// "Let agents start chats on my other devices".
    pub agents: bool,
    /// Devices that turned off "Take work from agents on other devices",
    /// sorted.
    #[serde(default)]
    pub refusing: Vec<String>,
}

impl Default for MeshSettings {
    fn default() -> Self {
        MeshSettings {
            agents: true,
            refusing: Vec::new(),
        }
    }
}

impl MeshSettings {
    /// Whether `device` takes work from agents on other devices.
    pub fn takes_work(&self, device: &str) -> bool {
        !self.refusing.iter().any(|d| d == device)
    }

    /// Why an agent on another device may not start work on `device`, or
    /// `None` when it may. `name` is how the person knows `device`.
    pub fn refusal(&self, device: &str, name: &str) -> Option<String> {
        if !self.agents {
            return Some(
                "Agents can't start work on your other devices: Mesh is off in Settings → Devices."
                    .into(),
            );
        }
        (!self.takes_work(device)).then(|| {
            format!(
                "{name} doesn't take work from agents on other devices (Settings → Devices → Mesh)."
            )
        })
    }
}

/// Who asked for a call that starts work: an agent's chat, through the MCP
/// server. Absent when a person did it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOrigin {
    /// The device the agent runs on.
    pub device_id: String,
    /// The agent's chat, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_switches_refuse_with_their_own_words() {
        let mut settings = MeshSettings::default();
        assert_eq!(settings.refusal("dev-b", "Studio"), None);
        settings.refusing = vec!["dev-b".into()];
        assert!(
            settings
                .refusal("dev-b", "Studio")
                .unwrap()
                .starts_with("Studio doesn't")
        );
        assert_eq!(settings.refusal("dev-c", "Attic"), None);
        settings.agents = false;
        assert!(
            settings
                .refusal("dev-c", "Attic")
                .unwrap()
                .contains("Mesh is off")
        );
    }
}
