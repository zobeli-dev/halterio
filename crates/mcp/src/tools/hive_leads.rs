//! Every lead of a bug briefs its whole crew (docs/design/hive.md §5, H13).
//!
//! A bug's crew is the union of its conversations' crews: the guide lists
//! them all to every conversation, and a resumed bug hears the held reports
//! of all of them. So a message from any lead of a bug (its own session or
//! one of its live conversations) to a crew session of that same bug is a
//! brief, as one from the session's own parent is: the crew rules, the
//! playbooks it names and the pull request attribution, and a header that
//! asks for `report_result`. The end of the turn it starts is reported to
//! the lead that sent it (`halterio_engine::parent_wake`); the crew
//! session's parent stays as it is.
//!
//! The lead's server decides, on the bug's computer, where every lead of the
//! bug is: the crew session may be anywhere. A lead of another bug, or a
//! session outside the Hive, sends a plain message as before.

use halterio_proto::{Chat, SidebarPreferencesState};
use halterio_rpc::methods;
use serde_json::json;

use super::Tools;

/// The header's middle for a brief from a lead that isn't the crew
/// session's parent; the desktop's transcript reads it as "Message from
/// <title>" (`crates/ui` `agent_message_display`).
pub(super) const LEAD_HEADER_MIDDLE: &str = ", a lead of your crew. ";

/// What a brief's header says after [`LEAD_HEADER_MIDDLE`]: as the
/// parent's (`orchestration::SIDE_HEADER_TAIL`), with the lead that asked
/// in place of the parent.
pub(super) const LEAD_HEADER_TAIL: &str = "Before your final reply, call the Halterio `report_result` tool with your status, a summary and your branch and files: that is what this lead reads. To ask it something, use `send_message`, chat ";

/// Who a message from this server's chat is to `target`'s crew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sender {
    /// `target`'s own parent.
    Parent,
    /// Another lead of the bug whose crew `target` is (H13).
    BugLead,
    /// Anyone else: a plain message.
    Other,
}

impl Tools {
    /// Whether this server's chat sends `target` a brief, and as whom.
    pub(super) async fn sender_to(&self, target: &Chat) -> Sender {
        let Some(origin) = self.halterio.origin().chat_id.as_deref() else {
            return Sender::Other;
        };
        let Some(parent) = target.parent_chat_id.as_deref() else {
            return Sender::Other;
        };
        if parent == origin {
            return Sender::Parent;
        }
        if self.hive_home.is_none() {
            return Sender::Other;
        }
        // An engine from before H13 stamps no bug id; then this chat is
        // the bug, and it has no other conversations.
        let bug = self.hive_bug.as_deref().unwrap_or(origin);
        if parent == bug {
            return Sender::BugLead;
        }
        if self.leads_of_bug(bug, parent).await {
            Sender::BugLead
        } else {
            Sender::Other
        }
    }

    /// Whether `chat_id` is one of `bug`'s live conversations: its
    /// `hive-thread:` row names the bug, the bug is in the Hive, and its
    /// session is top level and not settled (`halterio_engine::hive_threads`
    /// decides the same for the reports). Any failure reads as no.
    async fn leads_of_bug(&self, bug: &str, chat_id: &str) -> bool {
        let Ok(value) = self
            .halterio
            .snapshot(methods::WATCH_SIDEBAR_PREFERENCES, json!({}))
            .await
        else {
            return false;
        };
        let Ok(preferences) = serde_json::from_value::<SidebarPreferencesState>(value) else {
            return false;
        };
        if halterio_proto::hive::bug_of(&preferences.hive_threads, &preferences.hive, chat_id)
            != Some(bug)
        {
            return false;
        }
        let Ok(chats) = self.halterio.chats().await else {
            return false;
        };
        chats
            .iter()
            .any(|chat| chat.id == chat_id && chat.is_top_level() && !chat.archived)
    }
}
