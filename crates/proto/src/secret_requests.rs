//! Secret requests (docs/design/secret-requests.md): an agent asks the person
//! for a token, password, PIN or pairing code without the value ever entering
//! the conversation.
//!
//! Only the request (label, reason) is shared. The value goes from the
//! person's card straight to the engine that hosts the agent, which hands the
//! agent either a one-use [`SECRET_REF_PREFIX`] reference or the path of an
//! owner-only file. It never reaches a session doc, a journal, a transcript
//! or the model.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What a secret reference starts with. The rest is 32 lowercase hex digits.
pub const SECRET_REF_PREFIX: &str = "secret-ref:";

/// Whether `value` is a secret reference, by shape alone.
pub fn is_secret_ref(value: &str) -> bool {
    value
        .strip_prefix(SECRET_REF_PREFIX)
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// How the agent receives a saved secret.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretDelivery {
    /// A one-use reference the agent passes to a Halterio tool that takes
    /// one (an automation's tool settings). The agent never sees the value.
    #[default]
    SecretRef,
    /// An owner-only file the agent reads inside its own commands. The card
    /// tells the person the agent's commands can read it.
    File,
}

/// A card waiting for the person. No value, ever.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequest {
    pub id: String,
    pub chat_id: String,
    /// The card's title, such as "GitHub webhook secret".
    pub label: String,
    /// What it is for and where to get it.
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub delivery: SecretDelivery,
    pub created_at: DateTime<Utc>,
    /// When the agent stops waiting.
    pub expires_at: DateTime<Utc>,
}

/// `WatchSecretRequests` items: every open card the watch covers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequestsSnapshot {
    pub requests: Vec<SecretRequest>,
}

/// How a request ended, as `RequestSecret` reports it to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretRequestStatus {
    Saved,
    Declined,
    /// The agent's turn ended first, or the engine stopped.
    Cancelled,
    TimedOut,
}

impl SecretRequestStatus {
    /// What the agent should do next when no secret came back.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Saved => None,
            Self::Declined => Some(
                "The user declined. Don't ask for it in chat or another way; say what is \
                 blocked and go on without it.",
            ),
            Self::Cancelled => Some(
                "The card closed with your turn. Ask again only if the secret is still needed.",
            ),
            Self::TimedOut => Some(
                "No answer in time. Don't ask in chat; ask again only if it is still needed.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_refs_have_one_shape() {
        assert!(is_secret_ref("secret-ref:0123456789abcdef0123456789abcdef"));
        assert!(!is_secret_ref("secret-ref:0123456789ABCDEF0123456789ABCDEF"));
        assert!(!is_secret_ref("secret-ref:0123"));
        assert!(!is_secret_ref("hunter2"));
        assert!(!is_secret_ref(""));
    }

    #[test]
    fn delivery_defaults_to_a_reference() {
        let request: SecretRequest = serde_json::from_value(serde_json::json!({
            "id": "sr_1",
            "chatId": "c1",
            "label": "Token",
            "reason": "For the API",
            "createdAt": "2026-11-08T10:00:00Z",
            "expiresAt": "2026-11-08T10:10:00Z",
        }))
        .unwrap();
        assert_eq!(request.delivery, SecretDelivery::SecretRef);
    }
}
