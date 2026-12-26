//! Search message text across sessions (IM5, docs/design/message-search.md).
//!
//! `SearchMessages` asks an engine for the sessions whose saved messages match
//! a query. The engine answers from its own index of the sessions whose
//! snapshot it holds (`crates/engine/src/message_index.rs`).

use serde::{Deserialize, Serialize};

/// Shorter queries match nearly everything; the palette doesn't send them.
pub const MIN_QUERY_CHARS: usize = 2;
/// The most hits one answer carries.
pub const MAX_LIMIT: u16 = 100;

/// `SearchMessages` params.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMessagesRequest {
    pub query: String,
    /// Sessions to return, best first (default 20, at most [`MAX_LIMIT`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
}

/// Who wrote the matching message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageAuthor {
    User,
    Assistant,
}

/// One session's best match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSearchHit {
    pub chat_id: String,
    /// The matching message's entry id in the session doc.
    pub entry_id: String,
    pub author: MessageAuthor,
    /// When the message was written, epoch millis.
    pub created_at: i64,
    /// A short excerpt around the match, on one line.
    pub snippet: String,
    /// `[start, end)` byte ranges of the matched words within `snippet`.
    pub ranges: Vec<(u32, u32)>,
    /// Messages in this session that match, the best one included (counted
    /// among the engine's best thousand matches).
    pub matches: u32,
}

/// `SearchMessages` reply.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMessagesResponse {
    pub hits: Vec<MessageSearchHit>,
    /// The engine is still indexing sessions it found at start: more may match
    /// once it's done.
    #[serde(default)]
    pub indexing: bool,
}
