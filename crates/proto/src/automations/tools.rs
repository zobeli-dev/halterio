//! Tools an automation's runs can use: MCP servers such as Slack or Linear.
//!
//! The Halterio MCP server, which every run already has, starts them for the
//! agent and offers their tools as `<name>__<tool>`, so this works the same
//! in every harness. Their secrets (`env` values) are write-only: the engine
//! keeps them in a private file next to the store and never sends them back.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Most tools an automation can have.
pub const MAX_TOOLS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTool {
    /// A [`TOOL_PRESETS`] id (`slack`, `linear`, …) or `custom`.
    pub kind: String,
    /// Unique per automation, lowercase: the server's name, and the prefix
    /// of its tools (`slack__post_message`).
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// The environment the server needs. Values are write-only: views carry
    /// them empty, and an empty value on save keeps the stored one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Views only: every value in `env` is stored.
    #[serde(default)]
    pub ready: bool,
}

impl AutomationTool {
    pub fn label(&self) -> String {
        tool_preset(&self.kind)
            .map(|p| p.name.to_string())
            .unwrap_or_else(|| self.name.clone())
    }
}

/// One environment value a preset asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSecret {
    pub key: &'static str,
    pub label: &'static str,
}

/// A ready-made MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub secrets: &'static [ToolSecret],
    /// Where to get the secrets, or how sign-in works.
    pub help: &'static str,
}

pub const TOOL_PRESETS: [ToolPreset; 4] = [
    ToolPreset {
        id: "slack",
        name: "Slack",
        description: "Post messages and read channels",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-slack"],
        secrets: &[
            ToolSecret {
                key: "SLACK_BOT_TOKEN",
                label: "Bot token (xoxb-…)",
            },
            ToolSecret {
                key: "SLACK_TEAM_ID",
                label: "Workspace ID (T…)",
            },
        ],
        help: "Create a Slack app with chat:write and channels:read, install it, and copy its bot token.",
    },
    ToolPreset {
        id: "linear",
        name: "Linear",
        description: "Read, create and update issues",
        command: "npx",
        args: &["-y", "mcp-remote", "https://mcp.linear.app/mcp"],
        secrets: &[],
        help: "Signs in with Linear in your browser the first time it runs. Press Test once to sign in.",
    },
    ToolPreset {
        id: "sentry",
        name: "Sentry",
        description: "Read issues, events and releases",
        command: "npx",
        args: &["-y", "@sentry/mcp-server@latest"],
        secrets: &[ToolSecret {
            key: "SENTRY_ACCESS_TOKEN",
            label: "Auth token",
        }],
        help: "Create a user auth token in Sentry with org:read, project:read and event:read.",
    },
    ToolPreset {
        id: "notion",
        name: "Notion",
        description: "Read and write pages and databases",
        command: "npx",
        args: &["-y", "@notionhq/notion-mcp-server"],
        secrets: &[ToolSecret {
            key: "NOTION_TOKEN",
            label: "Integration secret (ntn_…)",
        }],
        help: "Create an internal integration in Notion and share the pages it should see with it.",
    },
];

pub fn tool_preset(id: &str) -> Option<&'static ToolPreset> {
    TOOL_PRESETS.iter().find(|p| p.id == id)
}

/// A preset as a tool, its secrets still empty.
pub fn tool_from_preset(id: &str) -> Option<AutomationTool> {
    let preset = tool_preset(id)?;
    Some(AutomationTool {
        kind: preset.id.into(),
        name: preset.id.into(),
        command: preset.command.into(),
        args: preset.args.iter().map(|a| a.to_string()).collect(),
        env: preset
            .secrets
            .iter()
            .map(|s| (s.key.to_string(), String::new()))
            .collect(),
        ready: preset.secrets.is_empty(),
    })
}

/// Split a command line into program and arguments (`"…"` and `'…'` quote).
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A tool's server name: lowercase letters, digits, `-` and `_`.
pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 24
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_become_tools() {
        let slack = tool_from_preset("slack").unwrap();
        assert_eq!(slack.command, "npx");
        assert_eq!(slack.env.len(), 2);
        assert!(!slack.ready);
        assert!(tool_from_preset("linear").unwrap().ready);
        for preset in TOOL_PRESETS {
            assert!(valid_tool_name(preset.id));
        }
    }

    #[test]
    fn command_lines_split() {
        assert_eq!(
            split_command(r#"npx -y "my server" --flag='a b' ''"#),
            vec!["npx", "-y", "my server", "--flag=a b", ""]
        );
        assert!(!valid_tool_name("Slack"));
        assert!(!valid_tool_name("a b"));
    }
}
