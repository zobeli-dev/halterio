//! Fork from any message, and edit and resend (plan Q12). Both are
//! device-addressable: the chat's host cuts its transcript and asks its
//! harness to fork the native session.

use serde::{Deserialize, Serialize};

use crate::Chat;

/// `ForkChatAt`: a new chat holding `source_chat_id`'s history through the
/// turn of the user message `message_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkChatAtRequest {
    /// The new chat's id (the client mints it, so a retry is idempotent).
    pub chat_id: String,
    pub source_chat_id: String,
    pub message_id: String,
    /// Where the fork lists. Defaults to the source (a side chat of it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_chat_id: Option<String>,
    /// Run the fork in a new worktree made from the source checkout's
    /// HEAD (its uncommitted changes stay behind), instead of the source's
    /// own checkout.
    #[serde(default)]
    pub worktree: bool,
    /// IM1 "Start a new session from a summary": the fork is a session of
    /// its own (not a side chat), on the source's checkout, and its harness
    /// starts a fresh session handed the brief and the latest messages even
    /// when it could fork its own. A host advertises it with
    /// [`crate::workspace::capabilities::FORK_FROM_SUMMARY_V1`]; an older
    /// one would ignore the field and fork natively.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_summary: bool,
}

/// `EditChatMessage`: cut `chat_id` before its user message `message_id`.
/// The turns from that message on move to a new chat, `kept_chat_id`, which
/// keeps the chat's harness session. The client then sends the edited
/// message as the chat's next one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditChatMessageRequest {
    pub chat_id: String,
    pub message_id: String,
    pub kept_chat_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditChatMessageResponse {
    /// The edited chat, cut.
    pub chat: Chat,
    /// The copy holding the turns the edit dropped.
    pub kept: Chat,
}
