//! Connectors (IM9, docs/design/connectors.md): MCP servers set up once on a
//! computer, which every new session there gets.
//!
//! A connector is an automation tool ([`AutomationTool`]: the same presets,
//! the same `<name>__<tool>` names) kept per computer instead of per
//! automation. Its token is write-only: the engine keeps it in an owner-only
//! file and views carry `env` values empty with a `ready` flag, as for
//! automation tools.

use serde::{Deserialize, Serialize};

use crate::automations::{AutomationTool, TOOL_PRESETS, ToolPreset, valid_tool_name};

/// Most connectors a computer can have.
pub const MAX_CONNECTORS: usize = 16;
/// Most environment values one connector can have.
pub const MAX_CONNECTOR_ENV: usize = 8;
/// Longest environment value (a token), in bytes.
pub const MAX_CONNECTOR_VALUE_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connector {
    /// Kind, name (the tools' prefix), command, args, write-only `env` and
    /// the views' `ready`.
    #[serde(flatten)]
    pub tool: AutomationTool,
    /// Off: no session gets it, and its token stays stored.
    #[serde(default = "on")]
    pub enabled: bool,
    /// Projects (space ids) whose sessions don't get it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off_projects: Vec<String>,
}

fn on() -> bool {
    true
}

impl Connector {
    /// Whether a session in `space_id` (none: a session outside any
    /// project) starts it.
    pub fn applies_to(&self, space_id: Option<&str>) -> bool {
        self.enabled
            && space_id.is_none_or(|space| !self.off_projects.iter().any(|off| off == space))
    }
}

/// `ListConnectors`, and what `SaveConnector` / `RemoveConnector` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsSnapshot {
    #[serde(default)]
    pub connectors: Vec<Connector>,
}

/// The presets a connector can start from: the automation tools' presets
/// that work with a token alone. Linear's signs in through the browser
/// (OAuth through `mcp-remote`), which connectors don't do yet.
pub fn connector_presets() -> impl Iterator<Item = &'static ToolPreset> {
    TOOL_PRESETS.iter().filter(|p| p.id != "linear")
}

/// A connector's name: a tool name ([`valid_tool_name`]) without `__`,
/// which separates it from its tools' own names, and not `halterio`.
pub fn valid_connector_name(name: &str) -> bool {
    valid_tool_name(name) && !name.contains("__") && name != "halterio"
}

/// An environment variable name a connector may set: letters, digits and
/// `_`, not starting with a digit, and none that changes how a program
/// starts or what it loads.
pub fn valid_connector_env_key(key: &str) -> bool {
    const RESERVED: [&str; 8] = [
        "PATH",
        "HOME",
        "SHELL",
        "NODE_OPTIONS",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
    ];
    !key.is_empty()
        && key.len() <= 64
        && !key.starts_with(|c: char| c.is_ascii_digit())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !RESERVED.contains(&key.to_ascii_uppercase().as_str())
        && !key.to_ascii_uppercase().starts_with("HALTERIO_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::tool_from_preset;

    #[test]
    fn a_connector_reads_like_a_tool_and_is_on_by_default() {
        let json = serde_json::json!({
            "kind": "custom",
            "name": "stub",
            "command": "sh",
        });
        let connector: Connector = serde_json::from_value(json).unwrap();
        assert!(connector.enabled);
        assert!(connector.off_projects.is_empty());
        assert_eq!(connector.tool.name, "stub");
        let back = serde_json::to_value(&connector).unwrap();
        assert_eq!(back["name"], "stub");
        assert_eq!(back["enabled"], true);
        assert!(back.get("offProjects").is_none());
    }

    #[test]
    fn projects_can_turn_one_off() {
        let mut connector = Connector {
            tool: tool_from_preset("sentry").unwrap(),
            enabled: true,
            off_projects: vec!["space-b".into()],
        };
        assert!(connector.applies_to(Some("space-a")));
        assert!(!connector.applies_to(Some("space-b")));
        assert!(connector.applies_to(None));
        connector.enabled = false;
        assert!(!connector.applies_to(Some("space-a")));
    }

    #[test]
    fn presets_leave_out_browser_sign_in() {
        let ids: Vec<_> = connector_presets().map(|p| p.id).collect();
        assert_eq!(ids, vec!["slack", "sentry", "notion"]);
    }

    #[test]
    fn names_and_keys_are_checked() {
        assert!(valid_connector_name("github"));
        assert!(!valid_connector_name("a__b"));
        assert!(!valid_connector_name("halterio"));
        assert!(!valid_connector_name("GitHub"));
        assert!(valid_connector_env_key("GITHUB_TOKEN"));
        assert!(!valid_connector_env_key("PATH"));
        assert!(!valid_connector_env_key("ld_preload"));
        assert!(!valid_connector_env_key("HALTERIO_IPC_TOKEN"));
        assert!(!valid_connector_env_key("1X"));
        assert!(!valid_connector_env_key("A-B"));
        assert!(!valid_connector_env_key(""));
    }
}
