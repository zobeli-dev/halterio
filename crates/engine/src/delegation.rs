//! Delegation depth (Phase 7 O7, `docs/design/agent-orchestration.md` §4),
//! enforced by the engine.
//!
//! The Halterio MCP server checks the depth before it creates a chat, but a
//! raw `Mutate { op: createChat }` over IPC doesn't go
//! through it. This is the same rule at the engine: a new chat's parent must
//! sit less than `orchestration.maxDepth` levels down, and an agent's own
//! chat (`agentOrigin.chatId`) must too, before it starts chats at all.
//!
//! The limits come from this device's `ui-settings.json`, read on every
//! check, so a change in Settings applies to the next chat. The live-children
//! budget is the MCP server's: it knows which children its own calls are
//! still starting.

use std::path::Path;

use halterio_proto::Chat;
use halterio_proto::orchestration::{self, OrchestrationSettings};

/// The limits in `ui_settings` (`{data_dir}/ui-settings.json`); defaults
/// when there's no file, or no path (tests).
pub fn settings(ui_settings: Option<&Path>) -> OrchestrationSettings {
    ui_settings
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .map(|value| OrchestrationSettings::from_ui_settings(&value))
        .unwrap_or_default()
}

/// Why creating a chat under `parent` (for the agent of `origin`) is too
/// deep, or `None` when it may go ahead. `chat` looks a chat up wherever
/// this engine knows it. A voice orchestrator's chats are top level, so its
/// id never counts as a parent or an origin.
pub fn refusal(
    settings: &OrchestrationSettings,
    parent: Option<&str>,
    origin: Option<&str>,
    chat: &dyn Fn(&str) -> Option<Chat>,
) -> Option<String> {
    let parent_of = |id: &str| chat(id).map(|c| c.parent_chat_id);
    let counted = |id: &&str| !halterio_proto::voice::is_orchestrator_chat(id);
    if let Some(origin) = origin.filter(counted)
        && let Some(refusal) = settings.origin_refusal(orchestration::depth(origin, parent_of))
    {
        return Some(refusal);
    }
    let parent = parent.filter(counted)?;
    let depth = orchestration::depth(parent, parent_of);
    let title = chat(parent)
        .and_then(|c| c.title)
        .filter(|t| !t.trim().is_empty())
        .map_or_else(
            || format!("Chat {}", parent.get(..8).unwrap_or(parent)),
            |t| format!("\"{t}\""),
        );
    settings.depth_refusal(depth, &title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, parent: Option<&str>) -> Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "dev", "archived": false, "title": id.to_uppercase(),
            "createdAt": "2026-11-04T00:00:00Z", "parentChatId": parent,
        }))
        .unwrap()
    }

    #[test]
    fn the_depth_follows_the_setting_for_parents_and_origins() {
        let chats = [
            chat("root", None),
            chat("kid", Some("root")),
            chat("grand", Some("kid")),
        ];
        let find = |id: &str| chats.iter().find(|c| c.id == id).cloned();
        let one = OrchestrationSettings::default();
        assert_eq!(refusal(&one, Some("root"), Some("root"), &find), None);
        let deep = refusal(&one, Some("kid"), None, &find).unwrap();
        assert!(deep.starts_with("\"KID\" is 1 level deep"), "{deep}");
        assert!(
            refusal(&one, None, Some("kid"), &find)
                .unwrap()
                .contains("can't create chats")
        );
        let two = OrchestrationSettings {
            max_depth: 2,
            ..Default::default()
        };
        assert_eq!(refusal(&two, Some("kid"), Some("kid"), &find), None);
        assert!(refusal(&two, Some("grand"), None, &find).is_some());
        // An unknown parent is a top-level chat as far as this engine knows.
        assert_eq!(refusal(&one, Some("elsewhere"), None, &find), None);
        let voice = format!("{}dev", halterio_proto::voice::ORCHESTRATOR_CHAT_PREFIX);
        assert_eq!(refusal(&one, Some(&voice), Some(&voice), &find), None);
    }

    #[test]
    fn settings_come_from_ui_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ui-settings.json");
        assert_eq!(settings(Some(&path)), OrchestrationSettings::default());
        std::fs::write(
            &path,
            r#"{"sideChatsReportBack":true,"orchestration":{"maxDepth":2}}"#,
        )
        .unwrap();
        assert_eq!(settings(Some(&path)).max_depth, 2);
        assert_eq!(settings(Some(&path)).max_live_children, 8);
        assert_eq!(settings(None), OrchestrationSettings::default());
    }

    /// A raw `Mutate` can't go around the MCP server's depth check any more.
    #[tokio::test]
    async fn a_raw_create_chat_mutate_obeys_the_depth_setting() {
        use halterio_rpc::{RpcService, methods};
        let temp = tempfile::tempdir().unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(temp.path()).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            halterio_proto::HarnessId::Codex,
            None,
        )
        .unwrap();
        let rpc = core.rpc_service();
        let create = |id: &str, parent: Option<&str>, origin: Option<&str>| {
            let mut params = serde_json::json!({"op": "createChat", "chatId": id,
                "deviceId": core.device_id, "config": {"harness": "codex", "sandbox": "workspace-write"}});
            if let Some(parent) = parent {
                params["parentChatId"] = parent.into();
            }
            if let Some(origin) = origin {
                params["agentOrigin"] = serde_json::json!({ "chatId": origin });
            }
            params
        };
        rpc.handle(methods::MUTATE, create("root", None, None))
            .await
            .unwrap();
        rpc.handle(methods::MUTATE, create("kid", Some("root"), Some("root")))
            .await
            .unwrap();
        let err = rpc
            .handle(methods::MUTATE, create("grand", Some("kid"), None))
            .await
            .err()
            .expect("a grandchild is past the default depth");
        assert!(err.to_string().contains("at most 1 level deep"), "{err}");
        // An agent in a side chat can't start even a top-level chat.
        let err = rpc
            .handle(methods::MUTATE, create("loose", None, Some("kid")))
            .await
            .err()
            .expect("a side chat's agent is at the depth limit");
        assert!(err.to_string().contains("can't create chats"), "{err}");
        assert!(core.workspace.chat("grand").unwrap().is_none());

        std::fs::write(
            temp.path().join("ui-settings.json"),
            r#"{"orchestration":{"maxDepth":2,"maxLiveChildren":3}}"#,
        )
        .unwrap();
        let read = rpc
            .handle(methods::GET_ORCHESTRATION_SETTINGS, serde_json::json!({}))
            .await
            .unwrap();
        let read = match read {
            halterio_rpc::RpcReply::Value(value) => value,
            _ => panic!("a value"),
        };
        assert_eq!(
            read,
            serde_json::json!({ "maxDepth": 2, "maxLiveChildren": 3 })
        );
        rpc.handle(methods::MUTATE, create("grand", Some("kid"), Some("kid")))
            .await
            .unwrap();
        assert_eq!(
            core.workspace
                .chat("grand")
                .unwrap()
                .unwrap()
                .parent_chat_id
                .as_deref(),
            Some("kid")
        );
        assert!(
            rpc.handle(
                methods::MUTATE,
                create("great", Some("grand"), Some("grand"))
            )
            .await
            .is_err()
        );
    }
}
