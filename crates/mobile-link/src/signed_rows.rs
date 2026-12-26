//! Signed command rows from the phone (docs/design/one-connection-model.md
//! §5.2, P4).
//!
//! A phone doesn't write chat docs: it calls `QueueCommand` on a computer,
//! which writes the row. Over Direct Link that computer vouches for the phone
//! (the session is authenticated and its scopes were checked there). Through
//! the account relay it can't tell the phone from any other token holder, so
//! the phone seals the command itself, with the signing key the account
//! directory lists for it, and the chat's host checks that seal before it
//! runs the command. The apps seal every `QueueCommand` ([`seal_queue_command`]);
//! a computer that doesn't need the seal ignores it.

use halterio_proto::signed_rows::{RowKind, valid_row_id};
use halterio_remote::{SigningKey, seal_row};

use crate::LinkError;
use crate::account_directory::{account_device_id, seed};

/// Seal `QueueCommand` params (JSON: `{chatId, command, …}`) with this
/// phone's directory signing key: adds `commandId` (kept when the params
/// have a valid one) and `seal: {signer, sig}` over the chat, the id and the
/// command exactly as it will be sent. Returns the params as JSON.
#[uniffi::export]
pub fn seal_queue_command(
    private_key: Vec<u8>,
    signing_seed: Vec<u8>,
    params: String,
) -> Result<String, LinkError> {
    let failed = |message: &str| LinkError::Failed {
        message: message.into(),
    };
    let mut params: serde_json::Value =
        serde_json::from_str(&params).map_err(|err| LinkError::Failed {
            message: format!("params: {err}"),
        })?;
    let chat_id = params
        .get("chatId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| failed("QueueCommand params need a chatId"))?
        .to_string();
    let command = params
        .get("command")
        .filter(|c| c.is_object())
        .cloned()
        .ok_or_else(|| failed("QueueCommand params need a command"))?;
    let command_id = match params.get("commandId").and_then(serde_json::Value::as_str) {
        Some(id) if valid_row_id(id) => id.to_string(),
        _ => new_command_id()?,
    };
    let signer = account_device_id(private_key)?;
    let key = SigningKey::from_seed(seed(&signing_seed)?);
    let seal = seal_row(
        &key,
        &signer,
        RowKind::Command,
        &chat_id,
        &command_id,
        &command,
    );
    params["commandId"] = serde_json::Value::String(command_id);
    params["seal"] = serde_json::to_value(seal).map_err(|err| LinkError::Failed {
        message: err.to_string(),
    })?;
    Ok(params.to_string())
}

/// A random UUID (v4) for a command id.
fn new_command_id() -> Result<String, LinkError> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|err| LinkError::Failed {
        message: format!("random: {err}"),
    })?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::signed_rows::{RowSeal, body_hash};

    #[test]
    fn the_seal_covers_the_chat_the_id_and_the_command_as_sent() {
        let private = vec![7u8; 32];
        let seed = vec![9u8; 32];
        let params = r#"{"chatId":"chat-1","command":{"kind":"steer","prompt":"go","messageId":"m1"},"targetDeviceId":null}"#;
        let sealed: serde_json::Value = serde_json::from_str(
            &seal_queue_command(private.clone(), seed.clone(), params.into()).unwrap(),
        )
        .unwrap();
        let id = sealed["commandId"].as_str().unwrap();
        assert!(valid_row_id(id), "{id}");
        let seal: RowSeal = serde_json::from_value(sealed["seal"].clone()).unwrap();
        assert_eq!(seal.signer, account_device_id(private.clone()).unwrap());
        let public = SigningKey::from_seed([9; 32]).public_key();
        let hash = body_hash(&sealed["command"]);
        assert!(halterio_remote::verify_row(
            &public,
            &seal,
            RowKind::Command,
            "chat-1",
            id,
            &hash
        ));
        assert_eq!(sealed["targetDeviceId"], serde_json::Value::Null);

        // A valid id the app minted is kept; a bad one is replaced.
        let with_id = r#"{"chatId":"c","command":{"kind":"interrupt"},"commandId":"cmd-1"}"#;
        let kept: serde_json::Value = serde_json::from_str(
            &seal_queue_command(private.clone(), seed.clone(), with_id.into()).unwrap(),
        )
        .unwrap();
        assert_eq!(kept["commandId"], "cmd-1");
        let bad = r#"{"chatId":"c","command":{"kind":"interrupt"},"commandId":"a b"}"#;
        let fresh: serde_json::Value = serde_json::from_str(
            &seal_queue_command(private.clone(), seed.clone(), bad.into()).unwrap(),
        )
        .unwrap();
        assert_ne!(fresh["commandId"], "a b");
        // Params without a chat or command aren't sealed.
        assert!(seal_queue_command(private, seed, r#"{"chatId":"c"}"#.into()).is_err());
    }
}
