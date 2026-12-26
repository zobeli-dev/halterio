//! Customizations through the agent's MCP tools, over the real IPC
//! WebSocket with the agent-scoped token (docs/customizations.md): an agent
//! makes one, can't allow it however it asks, the person allows it from
//! the app's connection, and then it runs.

use std::sync::Arc;

use async_trait::async_trait;
use halterio_engine::customizations::Customizations;
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_rpc::{RpcError, RpcReply, RpcService, connect_ws, ipc_auth, methods};
use serde_json::{Value, json};

struct Engine(Customizations);

#[async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        self.0.dispatch(method, params).await
    }
}

fn have(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

#[tokio::test]
async fn an_agent_makes_a_customization_and_only_the_person_allows_it() {
    let data = tempfile::tempdir().unwrap();
    let customizations = Customizations::open(data.path());
    let full = ipc_auth::issue_token(data.path()).unwrap();
    let agent = ipc_auth::issue_agent_token(data.path()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(halterio_rpc::serve_ws_listener_scoped(
        listener,
        Arc::new(Engine(customizations.clone())),
        full.clone(),
        Some(agent.clone()),
    ));

    // The agent's MCP server dials with the agent token, as the engine
    // injects it.
    let agent_rpc = connect_ws(&url, Some(&agent)).await.unwrap();
    let halterio = Arc::new(Halterio::with_client(agent_rpc, Origin::default()));
    let tools = Tools::new(halterio.clone());
    for tool in [
        "create_customization",
        "list_customizations",
        "describe_elements",
        "customization_status",
    ] {
        assert!(tools.has(tool), "{tool}");
    }

    let described = tools.call("describe_elements", json!({})).await.unwrap();
    assert!(described["elements"].as_array().unwrap().iter().any(|e| e["selector"] == "#chat-composer"));

    let made = tools
        .call(
            "create_customization",
            json!({ "id": "checkout", "name": "Checkout", "commands": ["git"] }),
        )
        .await
        .unwrap();
    assert_eq!(made["item"]["status"], "waiting", "{made}");
    assert!(made["next"].as_str().unwrap().contains("waits for the person"));
    let digest = made["item"]["digest"].clone();
    let dir = std::path::PathBuf::from(made["dir"].as_str().unwrap());
    std::fs::write(
        dir.join("service.luau"),
        r#"halterio.serve("version", function() return halterio.run("git", { "--version" }) end)"#,
    )
    .unwrap();

    // However the agent asks, it can't allow it.
    let refused = halterio
        .call(
            methods::DECIDE_CUSTOMIZATION,
            json!({ "id": "checkout", "digest": digest, "allow": true }),
        )
        .await
        .unwrap_err();
    assert!(format!("{refused:#}").contains("Only the person"), "{refused:#}");
    // Nor call its service: that's the window's (security audit 2026-12-05,
    // LO-5), refused before any handler runs.
    let not_yours = halterio
        .call(
            methods::CALL_CUSTOMIZATION_SERVICE,
            json!({ "id": "checkout", "method": "version" }),
        )
        .await
        .unwrap_err();
    assert!(format!("{not_yours:#}").contains("Only the person"), "{not_yours:#}");
    let status = tools.call("customization_status", json!({ "id": "checkout" })).await.unwrap();
    assert_eq!(status["status"], "waiting");
    // The service the agent wrote is what the person allows: its own digest.
    assert_ne!(status["digest"], digest);
    let digest = status["digest"].clone();

    // The person, from the app's connection.
    let app = connect_ws(&url, Some(&full)).await.unwrap();
    let not_yet = app
        .call(
            methods::CALL_CUSTOMIZATION_SERVICE,
            json!({ "id": "checkout", "method": "version" }),
        )
        .await
        .unwrap();
    assert_eq!(not_yet["reason"], "not_approved");
    let allowed = app
        .call(
            methods::DECIDE_CUSTOMIZATION,
            json!({ "id": "checkout", "digest": digest, "allow": true }),
        )
        .await
        .unwrap();
    assert_eq!(allowed["status"], "on");
    let listed = tools.call("list_customizations", json!({})).await.unwrap();
    assert_eq!(listed["customizations"][0]["status"], "on");

    if have("git") {
        let ran = app
            .call(
                methods::CALL_CUSTOMIZATION_SERVICE,
                json!({ "id": "checkout", "method": "version" }),
            )
            .await
            .unwrap();
        assert_eq!(ran["ok"], true, "{ran}");
        let status = tools.call("customization_status", json!({ "id": "checkout" })).await.unwrap();
        assert_eq!(status["serviceStatus"]["methods"], json!(["version"]), "{status}");
    }
}
