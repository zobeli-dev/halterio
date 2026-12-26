//! Importing a session the agent's own CLI started (plan Q10): Claude Code,
//! Codex and opencode keep their conversations on disk, and the app lists
//! them, copies one's transcript into a chat and resumes the same native
//! session from there.

use serde::{Deserialize, Serialize};

use crate::HarnessId;

/// One conversation in a CLI's own session store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliSession {
    pub harness: HarnessId,
    /// The CLI's own id: what `--resume <id>` (Claude Code), `codex resume
    /// <id>` and `opencode --session <id>` take.
    pub session_id: String,
    /// Where the CLI ran. Sessions are listed by it.
    pub cwd: String,
    /// The first request, on one line.
    pub title: String,
    /// Epoch millis of the last write.
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The chat already holding this session, when it was imported (or
    /// started in the app): opening that beats a second copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

/// One store looked at, for the picker's empty state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliSessionSource {
    pub harness: HarnessId,
    /// The directory or database read.
    pub path: String,
    pub found: bool,
    /// Why it couldn't be read, when it exists but failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `ListCliSessions`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCliSessionsRequest {
    /// Only sessions that ran in this folder or below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCliSessionsResponse {
    /// Newest first.
    pub sessions: Vec<CliSession>,
    pub sources: Vec<CliSessionSource>,
}

/// `ImportCliSession`: a new chat with the session's transcript, resuming
/// the same native session. Answers with the chat row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCliSessionRequest {
    pub chat_id: String,
    pub harness: HarnessId,
    pub session_id: String,
    /// The project the chat joins. Without one, the chat is project-less on
    /// this device, still in the session's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
}
