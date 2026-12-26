//! Security review 2026-11-26 (docs/security/account-remote-review.md) in a
//! real engine: what another signed-in device gets through the account relay.

use std::sync::Arc;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_proto::HarnessId;
use halterio_rpc::methods;
use serde_json::json;

fn engine(dir: &std::path::Path) -> EngineCore {
    EngineCore::assemble(
        &dir.join("data"),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap()
}

/// A-02: a session started over the relay works in its own scratch folder or
/// a project's, never at `/`, in the home folder or in the engine's data.
#[tokio::test]
async fn a_relay_peer_starts_sessions_only_in_project_or_scratch_folders() {
    let dir = tempfile::tempdir().unwrap();
    let core = engine(dir.path());
    let relay = halterio_rpc::memory_client(core.relay_service());
    let local = halterio_rpc::memory_client(core.rpc_service());
    let device = core.device_id.clone();
    let project = dir.path().join("app");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_string_lossy().into_owned();
    core.workspace
        .create_space("space", &device, &project, None, false)
        .unwrap();
    let create = |n: u32, cwd: serde_json::Value| json!({ "op": "createChat", "chatId": format!("chat-{n}"), "deviceId": device, "cwd": cwd });
    let data = dir.path().join("data").to_string_lossy().into_owned();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    for (n, cwd) in [(1, "/".to_string()), (2, home), (3, data)] {
        let err = relay
            .call(methods::MUTATE, create(n, json!(cwd)))
            .await
            .expect_err(&cwd);
        assert!(err.to_string().contains("another device"), "{cwd}: {err}");
    }
    for (n, cwd) in [(4, json!("~")), (5, json!(null)), (6, json!(project))] {
        relay
            .call(methods::MUTATE, create(n, cwd.clone()))
            .await
            .unwrap_or_else(|err| panic!("{cwd}: {err}"));
    }
    let scratch = core.workspace.chat("chat-4").unwrap().unwrap();
    assert!(scratch.cwd.unwrap().contains("scratch"));
    // This computer's own app still points a session anywhere.
    local
        .call(methods::MUTATE, create(7, json!("/")))
        .await
        .unwrap();
    // Nor does a relay peer point a session at `/` afterwards.
    let err = relay
        .call(
            methods::MUTATE,
            json!({ "op": "setChatCwd", "chatId": "chat-6", "cwd": "/" }),
        )
        .await
        .expect_err("setChatCwd to /");
    assert!(err.to_string().contains("another device"), "{err}");
}

/// A-05 and A-08: no customization, and none of an automation run's own
/// calls, over the relay.
#[tokio::test]
async fn a_relay_peer_reaches_no_customization_or_automation_agent_call() {
    let dir = tempfile::tempdir().unwrap();
    let core = engine(dir.path());
    let relay = halterio_rpc::memory_client(core.relay_service());
    let local = halterio_rpc::memory_client(core.rpc_service());
    local
        .call(methods::LIST_CUSTOMIZATIONS, json!({}))
        .await
        .expect("this computer's app lists them");
    for method in [
        methods::LIST_CUSTOMIZATIONS,
        methods::NEW_CUSTOMIZATION,
        methods::CALL_CUSTOMIZATION_SERVICE,
        methods::CUSTOMIZATION_STATUS,
        methods::ANSWER_CUSTOMIZATION_REQUEST,
    ] {
        let err = relay
            .call(method, json!({ "id": "x" }))
            .await
            .expect_err(method);
        assert!(
            err.to_string().contains("Customizations belong"),
            "{method}: {err}"
        );
    }
    for method in [
        methods::PROPOSE_AUTOMATION_CHANGE,
        methods::REPORT_AUTOMATION_RESULT,
        methods::RESCHEDULE_AUTOMATION,
    ] {
        let err = relay
            .call(method, json!({ "chatId": "c", "automationId": "a" }))
            .await
            .expect_err(method);
        assert!(
            err.to_string().contains("automation’s own run"),
            "{method}: {err}"
        );
    }
}
