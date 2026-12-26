//! The Halterio bot as the person's account sees it
//! (docs/design/halterio-bot.md §11.5 "Routes for the apps", §11.6): the
//! Linear and GitHub links, which computer takes tasks, and the recent
//! tasks. The engine reads them from the edge's `/bot/*` routes with the
//! account bearer and hands them to Settings → Integrations as they are.
//!
//! Field names follow the edge (`edge/src/bot/routes.ts`, `bot.ts`). Every
//! field the apps don't need to act is optional, so an edge that adds one
//! doesn't break an older app.

use serde::{Deserialize, Serialize};

/// `target` when tasks go to the account's Cloud computer (the default).
pub const CLOUD_TARGET: &str = "cloud";

/// `GET /bot/settings`. An edge with the bot switched off (`BOT_INTAKE`) or
/// a signed-out app reads as the default: `intake: false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAccountSettings {
    /// The edge takes tasks at all. Off: the page says "Not available yet".
    #[serde(default)]
    pub intake: bool,
    /// [`CLOUD_TARGET`] or the account device id that takes tasks.
    #[serde(default = "cloud_target")]
    pub target: String,
    #[serde(default)]
    pub linear: BotLinear,
    #[serde(default)]
    pub github: BotGithub,
    /// Where a person who isn't linked is sent (Settings → Integrations).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_url: Option<String>,
}

fn cloud_target() -> String {
    CLOUD_TARGET.into()
}

impl Default for BotAccountSettings {
    fn default() -> Self {
        Self {
            intake: false,
            target: cloud_target(),
            linear: BotLinear::default(),
            github: BotGithub::default(),
            connect_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLinear {
    /// The server has a Linear app to install (its client id and secret).
    #[serde(default)]
    pub available: bool,
    /// The person's own links, one per Linear workspace.
    #[serde(default)]
    pub links: Vec<BotLinearLink>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotLinearLink {
    pub organization_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_name: Option<String>,
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// The Halterio app is installed in that workspace: delegating works.
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub linked_at: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotGithub {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked: Option<BotGithubLink>,
    /// The Halterio GitHub App's install page, when the vault knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotGithubLink {
    pub id: i64,
    pub login: String,
    #[serde(default)]
    pub linked_at: i64,
}

/// `GET /bot/tasks`: the last 50, newest first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTaskList {
    #[serde(default)]
    pub tasks: Vec<BotTaskRecord>,
}

/// One task as the edge lists it: never its text or token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotTaskRecord {
    pub id: String,
    /// `linear` or `github`.
    pub source: String,
    #[serde(default)]
    pub conversation: String,
    #[serde(default)]
    pub title: String,
    pub state: BotTaskState,
    /// [`CLOUD_TARGET`] or the account device id.
    #[serde(default = "cloud_target")]
    pub computer: String,
    /// The Cloud computer's own id (`cc-…`), when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_id: Option<String>,
    /// Milliseconds since the epoch.
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_url: Option<String>,
    /// Why it failed, or how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The Linear issue or GitHub thread it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_url: Option<String>,
}

/// A task's state on the edge (`edge/src/bot/bot.ts` `TaskState`). One the
/// app doesn't know yet reads as [`BotTaskState::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BotTaskState {
    Waiting,
    Delivered,
    Running,
    Asking,
    Finished,
    Failed,
    #[serde(other)]
    Other,
}

/// `BotLinearInstall`: the Linear consent page to open in the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotInstallLink {
    pub url: String,
}

/// `BotLinkGithub`: the GitHub user now linked, or that the person has to
/// sign in to GitHub in Halterio first (the vault has no GitHub identity).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotGithubLinked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked: Option<BotGithubLink>,
    #[serde(default)]
    pub needs_github_sign_in: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edge_settings_reply_parses() {
        let s: BotAccountSettings = serde_json::from_value(serde_json::json!({
            "intake": true,
            "target": "cloud",
            "linear": {
                "available": true,
                "installUrl": "https://api.halterio.com/bot/linear/install",
                "workspaces": [{ "id": "org-1", "name": "Zobeli", "installed": true }],
                "links": [{ "organizationId": "org-1", "organizationName": "Zobeli",
                            "userId": "u-1", "userName": "Dana", "installed": true, "linkedAt": 1 }]
            },
            "github": { "linked": { "id": 7, "login": "dana", "linkedAt": 2 },
                        "installUrl": "https://github.com/apps/halterio/installations/new" },
            "connectUrl": "https://app.halterio.com/settings/integrations"
        }))
        .unwrap();
        assert!(s.intake);
        assert_eq!(s.linear.links[0].user_name.as_deref(), Some("Dana"));
        assert_eq!(s.github.linked.as_ref().unwrap().login, "dana");
        assert!(s.github.install_url.is_some());
    }

    #[test]
    fn a_missing_reply_is_off_on_cloud() {
        let s = BotAccountSettings::default();
        assert!(!s.intake);
        assert_eq!(s.target, CLOUD_TARGET);
        let s: BotAccountSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(s.target, CLOUD_TARGET);
        assert!(!s.intake);
    }

    #[test]
    fn a_task_with_a_new_state_still_reads() {
        let t: BotTaskRecord = serde_json::from_value(serde_json::json!({
            "id": "tsk_1", "source": "github", "conversation": "github:a/b#1", "kind": "new",
            "title": "a/b#1 Fix it", "state": "paused", "computer": "dev-1",
            "createdAt": 10, "updatedAt": 11
        }))
        .unwrap();
        assert_eq!(t.state, BotTaskState::Other);
        assert_eq!(t.computer, "dev-1");
    }
}
