//! Hand a session off to another computer (docs/design/session-handoff.md):
//! the work stops here, the conversation and the checkout's state (commits
//! nobody pushed, uncommitted and untracked files) go to the other computer,
//! and the session goes on there, so this one can be turned off.
//!
//! It stays the same session, with the same id: only the computer it runs on
//! changes, so every device keeps showing it where it was.
//!
//! `HandOffChat` runs on the session's own computer. It calls the others on
//! the target: [`PrepareChatHandoffRequest`] before anything stops,
//! [`PutChatHandoffChunkRequest`] for each piece,
//! [`ReceiveChatHandoffRequest`] to get everything ready, and, once the
//! session's row names the target, [`StartHandedOffChatRequest`].

use serde::{Deserialize, Serialize};

use crate::{Chat, HarnessId, SandboxLevel};

/// Bytes per piece before base64: under the account relay's 1 MiB messages.
pub const HANDOFF_CHUNK_BYTES: usize = 256 * 1024;
/// The most a handoff carries: a repository the target lacks goes whole.
pub const HANDOFF_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// `HandOffChat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOffChatRequest {
    pub chat_id: String,
    /// Names this handoff; the client mints it (a UUID).
    pub handoff_id: String,
    pub to_device_id: String,
    /// Start working there at once. Absent: only if the session was working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_working: Option<bool>,
}

/// `HandOffChat`'s answer. By then nothing more is needed from the source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandOffChatResult {
    /// The session, now on the other computer.
    pub chat: Chat,
    /// It was told to go on working.
    pub working: bool,
    /// The project wasn't there, so it was cloned.
    #[serde(default)]
    pub cloned: bool,
}

/// `PrepareChatHandoff`: can the target take the session, and what of its
/// repository does it have? Finds the project by its origin, or clones it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareChatHandoffRequest {
    pub handoff_id: String,
    /// The session to come: the handoff takes no other.
    pub session_id: String,
    pub origin_url: String,
    pub harness: HarnessId,
    pub sandbox: SandboxLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareChatHandoffResult {
    #[serde(default)]
    pub cloned: bool,
    /// Commits the target has: the source leaves out what they reach.
    #[serde(default)]
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HandoffFile {
    /// The session's row and what the target needs to know (JSON).
    Session,
    /// The conversation, as its document's snapshot.
    Conversation,
    /// The checkout's state, a git bundle.
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutChatHandoffChunkRequest {
    pub handoff_id: String,
    pub file: HandoffFile,
    pub offset: u64,
    pub data_base64: String,
}

/// `ReceiveChatHandoff` → `Chat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiveChatHandoffRequest {
    pub handoff_id: String,
}

/// `StartHandedOffChat`: the session is the target's now; take it over.
/// Asked twice, it starts once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartHandedOffChatRequest {
    pub handoff_id: String,
    /// The session's id. Not `chatId`: a call that names a chat is routed
    /// to its host, and this one names its target itself.
    pub session_id: String,
}
