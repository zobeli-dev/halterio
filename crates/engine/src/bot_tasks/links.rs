//! The session link a task's events carry: the app's conversation link,
//! `halterio://open/chat/<chat>?workspace=<locator>`. It must stay the same
//! as `crates/ui/src/links.rs` (`halterio_conversation_link`,
//! `workspace_locator`), which opens it.

use halterio_proto::{AuthState, WorkspaceScope};
use sha2::{Digest, Sha256};

/// The opaque locator of the workspace a chat lives in: enough for an app to
/// refuse a link to another workspace, with no ids in the URL.
pub(crate) fn workspace_locator(
    scope: WorkspaceScope,
    auth: &AuthState,
    device_id: &str,
) -> Option<String> {
    let identity = match scope {
        WorkspaceScope::Synced | WorkspaceScope::Development => {
            let AuthState::SignedIn { user, org_id } = auth else {
                return None;
            };
            format!(
                "user:{}:org:{}",
                user.id,
                org_id.as_deref().unwrap_or("personal")
            )
        }
        WorkspaceScope::Local => format!("device:{device_id}"),
    };
    let mut hash = Sha256::new();
    hash.update(format!("{scope:?}\0{identity}"));
    Some(format!("{:x}", hash.finalize())[..16].to_string())
}

pub(crate) fn conversation_link(chat_id: &str, workspace: &str) -> String {
    format!(
        "halterio://open/chat/{}?workspace={}",
        encode_component(chat_id),
        encode_component(workspace)
    )
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_link_names_the_chat_and_a_hashed_workspace() {
        let locator =
            workspace_locator(WorkspaceScope::Local, &AuthState::SignedOut, "dev-1").unwrap();
        assert_eq!(locator.len(), 16);
        assert!(!locator.contains("dev-1"));
        assert_eq!(
            conversation_link("c 1", &locator),
            format!("halterio://open/chat/c%201?workspace={locator}")
        );
        assert_eq!(
            workspace_locator(WorkspaceScope::Synced, &AuthState::SignedOut, "dev-1"),
            None
        );
    }
}
