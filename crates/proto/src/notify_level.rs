//! A notification level per session (IM15, docs/design/inbox.md). Each
//! session can ring for all activity (the default), only when it needs the
//! person (a question or a failure), or not at all. The level covers desktop
//! banners and the app's sounds; it never hides a session from the sidebar,
//! Needs you or the app icon's count.
//!
//! It is account-wide, in the synced registry's `preferences` rows
//! (`notify:<chatId>` with `level`), so every device rings the same way. A
//! side chat or a child session uses the stricter of its own level and its
//! ancestors', so quieting a parent quiets what it started.

use serde::{Deserialize, Serialize};

use crate::Chat;

/// Prefix of the per-session `preferences` rows (`notify:<chatId>`).
pub const NOTIFY_LEVEL_PREFIX: &str = "notify:";

/// How far up the parent chain [`effective_level`] looks. Side chats nest a
/// few levels at most (orchestration's `maxDepth`); the cap only guards a
/// cycle in damaged rows.
const MAX_DEPTH: usize = 16;

/// What a session rings for, from loudest to quietest. The order matters:
/// the stricter of two levels is the larger.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum NotifyLevel {
    /// Finished runs, questions and failures: today's behaviour.
    #[default]
    All,
    /// Questions and failures only.
    NeedsYou,
    /// Nothing.
    Muted,
}

impl NotifyLevel {
    pub const ALL: [Self; 3] = [Self::All, Self::NeedsYou, Self::Muted];

    /// The wire name, as stored in the `level` field.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::NeedsYou => "needsYou",
            Self::Muted => "muted",
        }
    }

    /// A stored name. An unknown one (from a newer app) reads as the default,
    /// so a session is never silenced by a value this build can't explain.
    pub fn parse(name: &str) -> Self {
        match name {
            "needsYou" => Self::NeedsYou,
            "muted" => Self::Muted,
            _ => Self::All,
        }
    }

    /// Whether this level lets an event through: `needs_you` for a question
    /// or a failure, false for a finished run.
    pub fn allows(self, needs_you: bool) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => needs_you,
            Self::Muted => false,
        }
    }
}

/// One session's level, as the sidebar preferences publish it. Only levels
/// other than [`NotifyLevel::All`] are listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotifyLevel {
    pub session_id: String,
    pub level: NotifyLevel,
}

/// `session_id`'s own level, ignoring its parents.
pub fn own_level(levels: &[SessionNotifyLevel], session_id: &str) -> NotifyLevel {
    levels
        .iter()
        .find(|level| level.session_id == session_id)
        .map_or(NotifyLevel::All, |level| level.level)
}

/// The level `session_id` rings at: the stricter of its own and every
/// ancestor's that is still listed in `chats`.
pub fn effective_level(
    chats: &[Chat],
    levels: &[SessionNotifyLevel],
    session_id: &str,
) -> NotifyLevel {
    effective_level_with_source(chats, levels, session_id).0
}

/// [`effective_level`], and the ancestor it comes from when that is stricter
/// than the session's own (`None` when the session's own level decides).
pub fn effective_level_with_source<'a>(
    chats: &'a [Chat],
    levels: &[SessionNotifyLevel],
    session_id: &str,
) -> (NotifyLevel, Option<&'a Chat>) {
    let mut level = own_level(levels, session_id);
    let mut source = None;
    if levels.is_empty() {
        return (level, source);
    }
    let mut current = chats.iter().find(|chat| chat.id == session_id);
    for _ in 0..MAX_DEPTH {
        let Some(parent) = current
            .and_then(|chat| chat.parent_chat_id.as_deref())
            .and_then(|parent| chats.iter().find(|chat| chat.id == parent))
        else {
            break;
        };
        let parent_level = own_level(levels, &parent.id);
        if parent_level > level {
            level = parent_level;
            source = Some(parent);
        }
        current = Some(parent);
    }
    (level, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "d", "archived": false,
            "createdAt": "2026-11-14T10:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    fn level(id: &str, level: NotifyLevel) -> SessionNotifyLevel {
        SessionNotifyLevel {
            session_id: id.into(),
            level,
        }
    }

    #[test]
    fn each_level_lets_through_what_it_names() {
        assert!(NotifyLevel::All.allows(false));
        assert!(NotifyLevel::All.allows(true));
        assert!(!NotifyLevel::NeedsYou.allows(false));
        assert!(NotifyLevel::NeedsYou.allows(true));
        assert!(!NotifyLevel::Muted.allows(false));
        assert!(!NotifyLevel::Muted.allows(true));
    }

    #[test]
    fn names_round_trip_and_unknown_ones_read_as_all() {
        for level in NotifyLevel::ALL {
            assert_eq!(NotifyLevel::parse(level.as_str()), level);
            assert_eq!(
                serde_json::to_value(level).unwrap(),
                serde_json::json!(level.as_str())
            );
        }
        assert_eq!(NotifyLevel::parse("loud"), NotifyLevel::All);
        assert_eq!(NotifyLevel::default(), NotifyLevel::All);
    }

    #[test]
    fn a_child_uses_the_stricter_of_its_own_level_and_its_ancestors() {
        let chats = [
            chat("top", None),
            chat("side", Some("top")),
            chat("grandchild", Some("side")),
            chat("other", None),
        ];
        // Nothing set: everything rings.
        assert_eq!(effective_level(&chats, &[], "grandchild"), NotifyLevel::All);

        // Quieting the parent quiets what it started, all the way down.
        let levels = [level("top", NotifyLevel::Muted)];
        assert_eq!(effective_level(&chats, &levels, "side"), NotifyLevel::Muted);
        assert_eq!(
            effective_level(&chats, &levels, "grandchild"),
            NotifyLevel::Muted
        );
        assert_eq!(effective_level(&chats, &levels, "other"), NotifyLevel::All);
        let (_, source) = effective_level_with_source(&chats, &levels, "grandchild");
        assert_eq!(source.map(|chat| chat.id.as_str()), Some("top"));

        // A child can be quieter than its parent, never louder.
        let levels = [
            level("top", NotifyLevel::NeedsYou),
            level("side", NotifyLevel::Muted),
        ];
        assert_eq!(
            effective_level(&chats, &levels, "top"),
            NotifyLevel::NeedsYou
        );
        assert_eq!(effective_level(&chats, &levels, "side"), NotifyLevel::Muted);
        let (level_now, source) = effective_level_with_source(&chats, &levels, "side");
        assert_eq!(
            (level_now, source.map(|c| c.id.as_str())),
            (NotifyLevel::Muted, None)
        );
        let levels = [
            level("top", NotifyLevel::Muted),
            level("side", NotifyLevel::NeedsYou),
        ];
        assert_eq!(effective_level(&chats, &levels, "side"), NotifyLevel::Muted);
    }

    #[test]
    fn a_parent_cycle_or_a_missing_parent_ends_the_walk() {
        let chats = [
            chat("a", Some("b")),
            chat("b", Some("a")),
            chat("orphan", Some("gone")),
        ];
        let levels = [level("b", NotifyLevel::NeedsYou)];
        assert_eq!(effective_level(&chats, &levels, "a"), NotifyLevel::NeedsYou);
        assert_eq!(effective_level(&chats, &levels, "orphan"), NotifyLevel::All);
    }
}
