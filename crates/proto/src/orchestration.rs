//! Delegation depth and budgets (Phase 7 O7,
//! `docs/design/agent-orchestration.md` §4).
//!
//! Two device settings, under `orchestration` in the app's
//! `ui-settings.json`:
//!
//! - `maxDepth`: how many levels of side chats a chat tree may have. 1 (the
//!   default) is one level: a side chat can't start chats of its own. At
//!   most [`MAX_DEPTH_LIMIT`].
//! - `maxLiveChildren`: how many side chats one root chat's whole tree may
//!   have running at once (default 8). It is a per-root cap; a per-device
//!   cap would be a sibling key in the same object.
//!
//! The engine enforces the depth on every `createChat`;
//! the Halterio MCP server checks both before it writes anything. These
//! helpers are shared so the two agree.

use serde::{Deserialize, Serialize};

use crate::Chat;

/// The `ui-settings.json` key that holds [`OrchestrationSettings`].
pub const SETTINGS_KEY: &str = "orchestration";
pub const DEFAULT_MAX_DEPTH: u32 = 1;
pub const MAX_DEPTH_LIMIT: u32 = 3;
pub const DEFAULT_MAX_LIVE_CHILDREN: u32 = 8;
pub const MAX_LIVE_CHILDREN_LIMIT: u32 = 64;
/// A parent walk gives up after this many links (a cycle, or a broken
/// tree), well past any depth the settings allow.
const WALK_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OrchestrationSettings {
    /// Levels of side chats below a top-level chat, 1..=[`MAX_DEPTH_LIMIT`].
    pub max_depth: u32,
    /// Side chats one root's tree may run at once,
    /// 1..=[`MAX_LIVE_CHILDREN_LIMIT`].
    pub max_live_children: u32,
}

impl Default for OrchestrationSettings {
    fn default() -> Self {
        Self {
            max_depth: DEFAULT_MAX_DEPTH,
            max_live_children: DEFAULT_MAX_LIVE_CHILDREN,
        }
    }
}

impl OrchestrationSettings {
    /// Within the allowed ranges.
    pub fn clamped(self) -> Self {
        Self {
            max_depth: self.max_depth.clamp(1, MAX_DEPTH_LIMIT),
            max_live_children: self.max_live_children.clamp(1, MAX_LIVE_CHILDREN_LIMIT),
        }
    }

    /// From a whole `ui-settings.json` value. A missing or malformed field
    /// keeps its default, so one bad value doesn't reset the other.
    pub fn from_ui_settings(value: &serde_json::Value) -> Self {
        let section = &value[SETTINGS_KEY];
        let field = |name: &str, default: u32| {
            section[name]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(default)
        };
        Self {
            max_depth: field("maxDepth", DEFAULT_MAX_DEPTH),
            max_live_children: field("maxLiveChildren", DEFAULT_MAX_LIVE_CHILDREN),
        }
        .clamped()
    }

    /// Why a new chat under a parent at `parent_depth` (0 for a top-level
    /// chat) would be too deep, or `None` when it fits.
    pub fn depth_refusal(&self, parent_depth: usize, parent_title: &str) -> Option<String> {
        let max = self.clamped().max_depth as usize;
        (parent_depth + 1 > max).then(|| {
            format!(
                "{parent_title} is {} deep, and side chats on this device go at most {} deep \
                 (orchestration.maxDepth, Settings → General → Side chats).",
                levels(parent_depth),
                levels(max),
            )
        })
    }

    /// Why the chat at `origin_depth` may not start chats of its own, or
    /// `None` when it may.
    pub fn origin_refusal(&self, origin_depth: usize) -> Option<String> {
        let max = self.clamped().max_depth as usize;
        (origin_depth >= max).then(|| {
            format!(
                "This chat is a side chat {} deep, and side chats on this device go at most {} deep \
                 (orchestration.maxDepth, Settings → General → Side chats), so it can't create \
                 chats of its own. Do the work in this chat, or ask the chat that started you.",
                levels(origin_depth),
                levels(max),
            )
        })
    }
}

fn levels(n: usize) -> String {
    if n == 1 {
        "1 level".to_owned()
    } else {
        format!("{n} levels")
    }
}

/// `chat_id`'s chain of ancestors, nearest first, as `parent_of` knows them:
/// it answers `Some(parent)` for a chat it knows, `None` for an unknown one,
/// which ends the walk. Stops at a cycle.
pub fn ancestors(chat_id: &str, parent_of: impl Fn(&str) -> Option<Option<String>>) -> Vec<String> {
    let mut chain: Vec<String> = Vec::new();
    let mut current = chat_id.to_owned();
    while chain.len() < WALK_LIMIT {
        let Some(Some(parent)) = parent_of(&current) else {
            break;
        };
        if parent == chat_id || chain.contains(&parent) {
            break;
        }
        chain.push(parent.clone());
        current = parent;
    }
    chain
}

/// How deep `chat_id` sits: 0 for a top-level chat, 1 for its side chat.
pub fn depth(chat_id: &str, parent_of: impl Fn(&str) -> Option<Option<String>>) -> usize {
    ancestors(chat_id, parent_of).len()
}

/// [`ancestors`] over a list of chats.
pub fn parent_in(chats: &[Chat]) -> impl Fn(&str) -> Option<Option<String>> + '_ {
    |id| {
        chats
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.parent_chat_id.clone())
    }
}

/// The top of `chat_id`'s tree: itself when it has no known parent.
pub fn root_of(chat_id: &str, chats: &[Chat]) -> String {
    ancestors(chat_id, parent_in(chats))
        .pop()
        .unwrap_or_else(|| chat_id.to_owned())
}

/// Every chat below `root` (not `root` itself), at any depth.
pub fn descendants<'a>(root: &str, chats: &'a [Chat]) -> Vec<&'a Chat> {
    let mut found: Vec<&Chat> = Vec::new();
    let mut frontier: Vec<String> = vec![root.to_owned()];
    while let Some(parent) = frontier.pop() {
        for chat in chats
            .iter()
            .filter(|c| c.parent_chat_id.as_deref() == Some(parent.as_str()))
        {
            if chat.id == root || found.iter().any(|f| f.id == chat.id) {
                continue;
            }
            found.push(chat);
            frontier.push(chat.id.clone());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "dev", "archived": false,
            "createdAt": "2026-11-04T00:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    #[test]
    fn settings_default_to_one_level_and_eight_running() {
        let settings = OrchestrationSettings::from_ui_settings(&serde_json::json!({}));
        assert_eq!(settings, OrchestrationSettings::default());
        assert_eq!((settings.max_depth, settings.max_live_children), (1, 8));
        let set = OrchestrationSettings::from_ui_settings(
            &serde_json::json!({ "orchestration": { "maxDepth": 9, "maxLiveChildren": 0 } }),
        );
        assert_eq!((set.max_depth, set.max_live_children), (3, 1));
        let half = OrchestrationSettings::from_ui_settings(
            &serde_json::json!({ "orchestration": { "maxDepth": "two", "maxLiveChildren": 4 } }),
        );
        assert_eq!((half.max_depth, half.max_live_children), (1, 4));
        let round: OrchestrationSettings =
            serde_json::from_value(serde_json::to_value(set).unwrap()).unwrap();
        assert_eq!(round, set);
    }

    #[test]
    fn depth_and_origin_refusals_follow_the_setting() {
        let one = OrchestrationSettings::default();
        assert_eq!(one.depth_refusal(0, "Root"), None);
        assert!(
            one.depth_refusal(1, "Child")
                .unwrap()
                .contains("at most 1 level deep")
        );
        assert_eq!(one.origin_refusal(0), None);
        assert!(
            one.origin_refusal(1)
                .unwrap()
                .contains("can't create chats")
        );
        let two = OrchestrationSettings {
            max_depth: 2,
            ..Default::default()
        };
        assert_eq!(two.depth_refusal(1, "Child"), None);
        assert!(
            two.depth_refusal(2, "Grandchild")
                .unwrap()
                .contains("2 levels deep")
        );
        assert_eq!(two.origin_refusal(1), None);
        assert!(two.origin_refusal(2).is_some());
    }

    #[test]
    fn walks_find_depth_root_and_subtree_and_survive_cycles() {
        let chats = vec![
            chat("root", None),
            chat("a", Some("root")),
            chat("b", Some("root")),
            chat("a1", Some("a")),
            chat("a1x", Some("a1")),
            chat("other", None),
            chat("loop1", Some("loop2")),
            chat("loop2", Some("loop1")),
        ];
        assert_eq!(depth("root", parent_in(&chats)), 0);
        assert_eq!(depth("a1x", parent_in(&chats)), 3);
        assert_eq!(root_of("a1x", &chats), "root");
        assert_eq!(root_of("other", &chats), "other");
        // An unknown chat ends the walk where the tree is known.
        assert_eq!(depth("ghost", parent_in(&chats)), 0);
        let mut below: Vec<&str> = descendants("root", &chats)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        below.sort();
        assert_eq!(below, ["a", "a1", "a1x", "b"]);
        assert_eq!(depth("loop1", parent_in(&chats)), 1);
        assert_eq!(descendants("loop1", &chats).len(), 1);
    }
}
