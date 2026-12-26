//! Side chats that need the person reach them (Phase 7 O4,
//! docs/design/agent-orchestration.md §4), for the iOS and Android apps.
//!
//! The desktop rules (`crates/ui/src/shell/side_chat_attention.rs`,
//! `session_lanes.rs`) work on its own app state; the phones compute each
//! chat's status themselves and pass it here, so both apps group, count and
//! order side chats the same way:
//!
//! - side chats leave the session list (`top_level`);
//! - a parent that is working or idle while a live side chat waits on an
//!   answer is grouped as waiting (`attention`); its own status stays its own;
//! - the parent's rollup, `3 side · 1 needs you`;
//! - its side chats: waiting on an answer, then failed, then by activity,
//!   each with a status pill and its own branch when it isn't the parent's;
//! - Stop all: every side chat that is working or waiting on an answer.

use std::collections::HashMap;

use halterio_proto::ChatIndicator;

/// A chat's status as the apps show it (`halterio_proto::ChatIndicator`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatStatus {
    Idle,
    Working,
    AwaitingInput,
    Errored,
    /// A finished turn nobody has looked at yet.
    Completed,
}

impl From<ChatStatus> for ChatIndicator {
    fn from(status: ChatStatus) -> Self {
        match status {
            ChatStatus::Idle => ChatIndicator::Idle,
            ChatStatus::Working => ChatIndicator::Working,
            ChatStatus::AwaitingInput => ChatIndicator::AwaitingInput,
            ChatStatus::Errored => ChatIndicator::Errored,
            ChatStatus::Completed => ChatIndicator::Completed,
        }
    }
}

/// One chat as the app knows it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ChatNode {
    pub id: String,
    pub parent_chat_id: Option<String>,
    pub archived: bool,
    /// The status the app shows for it.
    pub status: ChatStatus,
    /// The branch it works on, when known.
    pub branch: Option<String>,
    /// Its last activity (last message, else creation), in ms since the epoch.
    pub activity_ms: i64,
}

/// One live side chat under its parent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SideChatRow {
    pub id: String,
    pub status: ChatStatus,
    /// `Running`, `Needs you`, `Failed` or `Done`; none while idle.
    pub pill: Option<String>,
    /// Its branch, only when it differs from the parent's (a worktree of its own).
    pub branch: Option<String>,
    /// Its last activity, as given.
    pub activity_ms: i64,
}

/// What one chat's side chats mean for it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatFamily {
    pub id: String,
    /// False for side chats (and the voice orchestrator's chat): they stay out
    /// of the session list, as on the desktop.
    pub top_level: bool,
    /// What grouping and the Needs you count use: `AwaitingInput` while the
    /// chat is working or idle and a live side chat waits on an answer,
    /// otherwise its own status. Its row still shows its own.
    pub attention: ChatStatus,
    /// Its live (unarchived) side chats, those that need the person first.
    pub side_chats: Vec<SideChatRow>,
    /// Side chats waiting on an answer.
    pub needs_you: u32,
    /// The side chat that has waited longest on an answer, while it is what
    /// lifts this chat into Needs you (the chat itself is working or idle):
    /// the one to open for the person (desktop `blocked_side_chat`).
    pub blocked: Option<String>,
    /// `3 side`, when it has any live side chats.
    pub rollup: Option<String>,
    /// `1 needs you`, when one waits on an answer.
    pub rollup_needs_you: Option<String>,
    /// Side chats that are working or waiting on an answer: what Stop all
    /// interrupts (the `interrupt` command the Stop button sends).
    pub stop_all: Vec<String>,
}

/// A side chat's pill (the desktop lanes card's `status_pill`).
pub fn pill(status: ChatStatus) -> Option<&'static str> {
    match status {
        ChatStatus::Working => Some("Running"),
        ChatStatus::AwaitingInput => Some("Needs you"),
        ChatStatus::Errored => Some("Failed"),
        ChatStatus::Completed => Some("Done"),
        ChatStatus::Idle => None,
    }
}

/// One [`ChatFamily`] per chat of `chats`, in the same order.
#[uniffi::export]
pub fn chat_families(chats: Vec<ChatNode>) -> Vec<ChatFamily> {
    let mut children: HashMap<&str, Vec<&ChatNode>> = HashMap::new();
    for chat in &chats {
        if let Some(parent) = chat.parent_chat_id.as_deref()
            && !chat.archived
        {
            children.entry(parent).or_default().push(chat);
        }
    }
    chats
        .iter()
        .map(|chat| {
            let mut live = children.get(chat.id.as_str()).cloned().unwrap_or_default();
            // O7: with side chats of side chats, what needs the person and
            // what Stop all stops cover the whole tree; the rows and the
            // rollup's count stay one level deep.
            let below = descendants(&chat.id, &children);
            live.sort_by_key(|child| {
                let urgency = match child.status {
                    ChatStatus::AwaitingInput => 0,
                    ChatStatus::Errored => 1,
                    _ => 2,
                };
                (
                    urgency,
                    std::cmp::Reverse(child.activity_ms),
                    child.id.as_str(),
                )
            });
            let needs_you = below
                .iter()
                .filter(|child| child.status == ChatStatus::AwaitingInput)
                .count();
            let attention =
                if needs_you > 0 && matches!(chat.status, ChatStatus::Working | ChatStatus::Idle) {
                    ChatStatus::AwaitingInput
                } else {
                    chat.status
                };
            let blocked = (attention != chat.status)
                .then(|| {
                    below
                        .iter()
                        .filter(|child| child.status == ChatStatus::AwaitingInput)
                        .min_by_key(|child| (child.activity_ms, child.id.as_str()))
                        .map(|child| child.id.clone())
                })
                .flatten();
            ChatFamily {
                id: chat.id.clone(),
                blocked,
                top_level: chat.parent_chat_id.is_none()
                    && !halterio_proto::voice::is_orchestrator_chat(&chat.id),
                attention,
                needs_you: needs_you as u32,
                rollup: (!live.is_empty()).then(|| format!("{} side", live.len())),
                rollup_needs_you: (needs_you > 0).then(|| format!("{needs_you} needs you")),
                stop_all: below
                    .iter()
                    .filter(|child| {
                        matches!(
                            child.status,
                            ChatStatus::Working | ChatStatus::AwaitingInput
                        )
                    })
                    .map(|child| child.id.clone())
                    .collect(),
                side_chats: live
                    .iter()
                    .map(|child| SideChatRow {
                        id: child.id.clone(),
                        status: child.status,
                        pill: pill(child.status).map(str::to_owned),
                        branch: child
                            .branch
                            .clone()
                            .filter(|branch| Some(branch) != chat.branch.as_ref()),
                        activity_ms: child.activity_ms,
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Every live chat below `id`, at any depth, given each chat's live
/// children. Stops at a cycle.
fn descendants<'a>(id: &str, children: &HashMap<&str, Vec<&'a ChatNode>>) -> Vec<&'a ChatNode> {
    let mut found: Vec<&ChatNode> = Vec::new();
    let mut frontier = vec![id];
    while let Some(parent) = frontier.pop() {
        for child in children.get(parent).into_iter().flatten() {
            if child.id != id && !found.iter().any(|f| f.id == child.id) {
                found.push(child);
                frontier.push(&child.id);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::view::AttentionGroup;

    fn node(id: &str, parent: Option<&str>, status: ChatStatus, activity_ms: i64) -> ChatNode {
        ChatNode {
            id: id.into(),
            parent_chat_id: parent.map(str::to_owned),
            archived: false,
            status,
            branch: Some("main".into()),
            activity_ms,
        }
    }

    fn fleet() -> Vec<ChatNode> {
        let mut gone = node("gone", Some("lead"), ChatStatus::AwaitingInput, 9);
        gone.archived = true;
        let mut own_tree = node("docs", Some("lead"), ChatStatus::Working, 5);
        own_tree.branch = Some("halterio/swift-otter".into());
        vec![
            node("lead", None, ChatStatus::Working, 10),
            node("tests", Some("lead"), ChatStatus::AwaitingInput, 1),
            own_tree,
            node("lint", Some("lead"), ChatStatus::Idle, 8),
            node("bench", Some("lead"), ChatStatus::Errored, 2),
            gone,
            node("calm", None, ChatStatus::Idle, 3),
            node("calm-child", Some("calm"), ChatStatus::Completed, 4),
        ]
    }

    fn family<'a>(families: &'a [ChatFamily], id: &str) -> &'a ChatFamily {
        families.iter().find(|f| f.id == id).unwrap()
    }

    #[test]
    fn one_family_per_chat_in_order_with_side_chats_out_of_the_list() {
        let families = chat_families(fleet());
        let ids: Vec<&str> = families.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "lead",
                "tests",
                "docs",
                "lint",
                "bench",
                "gone",
                "calm",
                "calm-child"
            ]
        );
        let top: Vec<&str> = families
            .iter()
            .filter(|f| f.top_level)
            .map(|f| f.id.as_str())
            .collect();
        assert_eq!(top, ["lead", "calm"]);
        let orchestrator = format!("{}x", halterio_proto::voice::ORCHESTRATOR_CHAT_PREFIX);
        let families = chat_families(vec![node(&orchestrator, None, ChatStatus::Idle, 0)]);
        assert!(!families[0].top_level);
    }

    #[test]
    fn the_rollup_counts_live_side_chats_and_what_they_need() {
        let families = chat_families(fleet());
        let lead = family(&families, "lead");
        assert_eq!(lead.rollup.as_deref(), Some("4 side"));
        assert_eq!(lead.rollup_needs_you.as_deref(), Some("1 needs you"));
        assert_eq!(lead.needs_you, 1);
        let calm = family(&families, "calm");
        assert_eq!(calm.rollup.as_deref(), Some("1 side"));
        assert_eq!(calm.rollup_needs_you, None);
        let tests = family(&families, "tests");
        assert_eq!((tests.rollup.as_ref(), tests.side_chats.len()), (None, 0));
    }

    #[test]
    fn side_chats_that_need_the_person_lead_with_pills_and_their_own_branch() {
        let families = chat_families(fleet());
        let rows = &family(&families, "lead").side_chats;
        let order: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(order, ["tests", "bench", "lint", "docs"]);
        let pills: Vec<Option<&str>> = rows.iter().map(|r| r.pill.as_deref()).collect();
        assert_eq!(
            pills,
            [Some("Needs you"), Some("Failed"), None, Some("Running")]
        );
        let branches: Vec<Option<&str>> = rows.iter().map(|r| r.branch.as_deref()).collect();
        assert_eq!(branches, [None, None, None, Some("halterio/swift-otter")]);
        assert_eq!(
            family(&families, "calm").side_chats[0].pill.as_deref(),
            Some("Done")
        );
    }

    #[test]
    fn stop_all_takes_running_and_blocked_side_chats() {
        let families = chat_families(fleet());
        assert_eq!(family(&families, "lead").stop_all, ["tests", "docs"]);
        assert!(family(&families, "calm").stop_all.is_empty());
    }

    #[test]
    fn a_blocked_side_chat_lifts_its_parent_into_needs_you() {
        let group = |chats: Vec<ChatNode>, id: &str| {
            AttentionGroup::of(family(&chat_families(chats), id).attention.into())
        };
        assert_eq!(group(fleet(), "lead"), AttentionGroup::NeedsYou);
        assert_eq!(group(fleet(), "calm"), AttentionGroup::Recent);
        assert_eq!(
            family(&chat_families(fleet()), "lead").blocked.as_deref(),
            Some("tests")
        );
        // The one that has waited longest is the one to open.
        let mut chats = fleet();
        chats.push(node("later", Some("lead"), ChatStatus::AwaitingInput, 7));
        chats.push(node("earlier", Some("lead"), ChatStatus::AwaitingInput, 0));
        let families = chat_families(chats);
        assert_eq!(
            family(&families, "lead").blocked.as_deref(),
            Some("earlier")
        );
        assert_eq!(family(&families, "lead").needs_you, 3);
        // An idle parent is lifted too; a failed one keeps its own status.
        let mut chats = fleet();
        chats[0].status = ChatStatus::Idle;
        assert_eq!(
            family(&chat_families(chats.clone()), "lead").attention,
            ChatStatus::AwaitingInput
        );
        chats[0].status = ChatStatus::Errored;
        let families = chat_families(chats);
        assert_eq!(family(&families, "lead").attention, ChatStatus::Errored);
        // Its own failure is what to open, not the blocked side chat.
        assert_eq!(family(&families, "lead").blocked, None);
        // Answered, the parent is back to running.
        let mut chats = fleet();
        chats[1].status = ChatStatus::Working;
        assert_eq!(group(chats, "lead"), AttentionGroup::Running);
        // An archived side chat waiting on nothing anyone sees doesn't count.
        let mut chats = fleet();
        chats.remove(1);
        let families = chat_families(chats);
        assert_eq!(family(&families, "lead").needs_you, 0);
        assert_eq!(family(&families, "lead").attention, ChatStatus::Working);
        assert_eq!(family(&families, "lead").blocked, None);
    }

    /// O7: a blocked or running side chat of a side chat counts for the
    /// top-level chat; its rows and rollup count stay one level deep.
    #[test]
    fn side_chats_of_side_chats_reach_the_top_level_chat() {
        let mut chats = fleet();
        chats.push(node(
            "calm-grand",
            Some("calm-child"),
            ChatStatus::AwaitingInput,
            6,
        ));
        chats.push(node("lint-grand", Some("lint"), ChatStatus::Working, 6));
        let families = chat_families(chats);
        let calm = family(&families, "calm");
        assert_eq!(calm.attention, ChatStatus::AwaitingInput);
        assert_eq!(calm.blocked.as_deref(), Some("calm-grand"));
        assert_eq!(calm.rollup.as_deref(), Some("1 side"));
        assert_eq!(calm.rollup_needs_you.as_deref(), Some("1 needs you"));
        assert_eq!(calm.side_chats.len(), 1);
        assert_eq!(calm.stop_all, ["calm-grand"]);
        let lead = family(&families, "lead");
        assert!(
            lead.stop_all.contains(&"lint-grand".to_owned()),
            "{:?}",
            lead.stop_all
        );
        assert_eq!(lead.side_chats.len(), 4);
        assert!(!family(&families, "calm-grand").top_level);
    }
}
