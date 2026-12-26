//! Signed rows in synced chat docs (docs/design/one-connection-model.md §5.2,
//! P4): what a device signs when it writes a row that makes the chat's host
//! act, and how every reader rebuilds those bytes.
//!
//! Two kinds of row lead to an action: a command (`commands` in the session
//! doc: a prompt, a steer, a Stop, or an answer to a question or approval)
//! and a queued message (`queue`, sent as a turn when the agent is free).
//! Each carries a [`RowSeal`]: the signer's device id and its Ed25519
//! signature over [`row_message`].
//!
//! The message binds the row's kind, the chat, the row's id and a SHA-256 of
//! the row's body in [`canonical_json`], under a fixed domain:
//!
//! ```text
//! "halterio-signed-row-v1" 0x00
//! u32be(len) kind      ("command" | "queued")
//! u32be(len) chatId
//! u32be(len) rowId
//! sha256(canonical body)   (32 bytes)
//! ```
//!
//! - **A command's body** is its payload exactly as stored in the doc (the
//!   `payload` value: kind, prompt, attachment refs, the run request). The
//!   host hashes the stored value, not its own re-serialization, so a signer
//!   on another Halterio version (a field it doesn't know, a default it
//!   leaves out) still verifies.
//! - **A queued message's body** is `{"attachments": […], "text": …}`
//!   ([`queued_body`]): what reaches the agent. Its place in the queue, a
//!   Send later time and edit leases aren't signed; they change when it goes,
//!   not what.
//!
//! Lengths and the hash are fixed-size or prefixed, so no two rows share a
//! message. The id is the replay key: a host runs each command id once (its
//! processed ledger), and a copy into another chat changes the message.
//!
//! **Version 2** (security audit 2026-12-05, RC-2). A command's `expiresAt`
//! and the Mesh `agent` that asked for it sit beside its payload, so a
//! version 1 seal leaves them open to change. A version 2 seal signs the
//! same layout under [`ROW_DOMAIN_V2`], with the hash of
//! [`command_body_v2`]: `{"agent": …, "expiresAt": …, "payload": …}`. Its
//! `sig` starts with [`SIG_V2_PREFIX`], so a reader knows which message to
//! rebuild and a version 1 signature can't pass for a version 2 one (the
//! domains differ). Engines seal version 2 for hosts that advertise
//! `signed-rows-v2`. A host takes a version 1 command seal only while it
//! allows older Halterio apps. Phones still make them, for the plaintext
//! relay those apps use; over Direct Link the computer seals the row itself.
//! Queued messages keep version 1: nothing beside their body is acted on.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The domain every row signature is made under.
pub const ROW_DOMAIN: &str = "halterio-signed-row-v1";

/// The domain of a version 2 seal (module docs).
pub const ROW_DOMAIN_V2: &str = "halterio-signed-row-v2";

/// What a version 2 seal's `sig` starts with, before the base64url.
pub const SIG_V2_PREFIX: &str = "v2.";

/// Which kind of row a seal covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKind {
    /// An entry of the doc's `commands` ledger.
    Command,
    /// An entry of the doc's `queue`.
    Queued,
}

impl RowKind {
    pub fn name(self) -> &'static str {
        match self {
            RowKind::Command => "command",
            RowKind::Queued => "queued",
        }
    }
}

/// A row's signature: who signed (a device id: the account directory's, or
/// the host's own) and the Ed25519 signature over [`row_message`], base64url
/// without padding. Stored on the row as `signer` and `sig`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RowSeal {
    pub signer: String,
    pub sig: String,
}

/// `value` as canonical JSON: object members sorted by key (bytewise),
/// no whitespace, strings and numbers as `serde_json` writes them.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        // Scalars: serde_json's own form (escapes, number formatting).
        other => out.push_str(&other.to_string()),
    }
}

/// SHA-256 of `body` in [`canonical_json`].
pub fn body_hash(body: &Value) -> [u8; 32] {
    Sha256::digest(canonical_json(body).as_bytes()).into()
}

impl RowSeal {
    /// The seal's version: 2 when `sig` carries [`SIG_V2_PREFIX`], else 1.
    pub fn version(&self) -> u8 {
        if self.sig.starts_with(SIG_V2_PREFIX) {
            2
        } else {
            1
        }
    }
}

/// What a version 2 command seal signs: the stored payload, the row's
/// `expiresAt` and its Mesh `agent` (`null` when absent).
pub fn command_body_v2(payload: &Value, expires_at: Option<i64>, agent: &Value) -> Value {
    serde_json::json!({ "agent": agent, "expiresAt": expires_at, "payload": payload })
}

/// A queued message's signed body: its text and attachment refs.
pub fn queued_body(text: &str, attachments: &[String]) -> Value {
    serde_json::json!({ "attachments": attachments, "text": text })
}

/// The bytes a row's seal signs (module docs).
pub fn row_message(kind: RowKind, chat_id: &str, row_id: &str, body_hash: &[u8; 32]) -> Vec<u8> {
    domain_message(ROW_DOMAIN, kind, chat_id, row_id, body_hash)
}

/// [`row_message`] for a version 2 seal: the same layout under
/// [`ROW_DOMAIN_V2`]. `body_hash` is of [`command_body_v2`].
pub fn row_message_v2(
    kind: RowKind,
    chat_id: &str,
    row_id: &str,
    body_hash: &[u8; 32],
) -> Vec<u8> {
    domain_message(ROW_DOMAIN_V2, kind, chat_id, row_id, body_hash)
}

fn domain_message(
    domain: &str,
    kind: RowKind,
    chat_id: &str,
    row_id: &str,
    body_hash: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 1 + 12 + 64 + 32);
    out.extend_from_slice(domain.as_bytes());
    out.push(0);
    for field in [kind.name(), chat_id, row_id] {
        let len = u32::try_from(field.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(field.as_bytes());
    }
    out.extend_from_slice(body_hash);
    out
}

/// Prefixes the host keeps for its own notes and entries (goal rows,
/// auto-fix switches, sent queued messages, refusal entries): never a
/// command or queued row id (security audit review F1-2).
pub const RESERVED_ROW_ID_PREFIXES: &[&str] = &["goal-row:", "auto-fix-ci:", "queued:", "refused:"];

/// Whether `id` may name a row a client minted: 1–128 characters of
/// `[A-Za-z0-9_.:-]`. Engines mint UUIDs; phones mint the same.
pub fn valid_row_id(id: &str) -> bool {
    !id.is_empty()
        && !RESERVED_ROW_ID_PREFIXES
            .iter()
            .any(|prefix| id.starts_with(prefix))
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn canonical_json_sorts_members_and_drops_whitespace() {
        let value: Value = serde_json::from_str(
            r#"{ "z": 1, "a": { "y": [true, null, 2.5, "é\n"], "b": -3 }, "B": "" }"#,
        )
        .unwrap();
        assert_eq!(
            canonical_json(&value),
            r#"{"B":"","a":{"b":-3,"y":[true,null,2.5,"é\n"]},"z":1}"#
        );
    }

    #[test]
    fn member_order_and_spacing_do_not_change_the_hash() {
        let a: Value = serde_json::from_str(r#"{"kind":"steer","prompt":"go"}"#).unwrap();
        let b: Value =
            serde_json::from_str("{ \"prompt\" : \"go\",\n \"kind\": \"steer\" }").unwrap();
        assert_eq!(body_hash(&a), body_hash(&b));
        let c: Value = serde_json::from_str(r#"{"kind":"steer","prompt":"go!"}"#).unwrap();
        assert_ne!(body_hash(&a), body_hash(&c));
    }

    /// Test vectors: other implementations (the web app's, P3) must produce
    /// these bytes.
    #[test]
    fn vectors() {
        let body = serde_json::json!({ "kind": "steer", "prompt": "hello", "messageId": "m1" });
        assert_eq!(
            canonical_json(&body),
            r#"{"kind":"steer","messageId":"m1","prompt":"hello"}"#
        );
        assert_eq!(
            hex(&body_hash(&body)),
            "14bbef1c1304be7def475fc68e80835e90f0c1fe86fa05756cd76cfd2391653f"
        );
        let message = row_message(RowKind::Command, "chat-1", "cmd-1", &[0xab; 32]);
        let mut expected = b"halterio-signed-row-v1\0".to_vec();
        expected.extend_from_slice(&[0, 0, 0, 7]);
        expected.extend_from_slice(b"command");
        expected.extend_from_slice(&[0, 0, 0, 6]);
        expected.extend_from_slice(b"chat-1");
        expected.extend_from_slice(&[0, 0, 0, 5]);
        expected.extend_from_slice(b"cmd-1");
        expected.extend_from_slice(&[0xab; 32]);
        assert_eq!(message, expected);
        assert_eq!(
            canonical_json(&queued_body("hi", &["pending://a.png".into()])),
            r#"{"attachments":["pending://a.png"],"text":"hi"}"#
        );
    }

    #[test]
    fn version_two_signs_expiry_and_agent_under_its_own_domain() {
        let payload = serde_json::json!({ "kind": "steer", "prompt": "hello", "messageId": "m1" });
        let body = command_body_v2(&payload, Some(5), &Value::Null);
        assert_eq!(
            canonical_json(&body),
            r#"{"agent":null,"expiresAt":5,"payload":{"kind":"steer","messageId":"m1","prompt":"hello"}}"#
        );
        assert_ne!(
            body_hash(&body),
            body_hash(&command_body_v2(&payload, Some(6), &Value::Null))
        );
        assert_ne!(
            body_hash(&body),
            body_hash(&command_body_v2(&payload, Some(5), &serde_json::json!({"deviceId": "d"})))
        );
        let hash = [0xab; 32];
        let v2 = row_message_v2(RowKind::Command, "chat-1", "cmd-1", &hash);
        assert!(v2.starts_with(b"halterio-signed-row-v2\0"));
        assert_ne!(v2, row_message(RowKind::Command, "chat-1", "cmd-1", &hash));
        let seal = |sig: &str| RowSeal {
            signer: "d".into(),
            sig: sig.into(),
        };
        assert_eq!(seal("v2.abc").version(), 2);
        assert_eq!(seal("abc").version(), 1);
    }

    #[test]
    fn fields_are_length_prefixed() {
        // A chat id that ends where an id begins can't stand for another pair.
        let a = row_message(RowKind::Command, "ab", "c", &[0; 32]);
        let b = row_message(RowKind::Command, "a", "bc", &[0; 32]);
        assert_ne!(a, b);
        assert_ne!(
            row_message(RowKind::Command, "a", "b", &[0; 32]),
            row_message(RowKind::Queued, "a", "b", &[0; 32])
        );
    }

    #[test]
    fn row_ids_are_checked() {
        assert!(valid_row_id("0b7f3c1e-6c2d-4b8e-9a51-6f0d1c2b3a4e"));
        assert!(!valid_row_id(""));
        assert!(!valid_row_id("a\nb"));
        assert!(!valid_row_id(&"x".repeat(129)));
        // F1-2: the host's own note and entry spaces are never a row id.
        for reserved in ["goal-row:ab", "auto-fix-ci:default:1", "queued:c:r", "refused:r"] {
            assert!(!valid_row_id(reserved), "{reserved}");
        }
    }
}
