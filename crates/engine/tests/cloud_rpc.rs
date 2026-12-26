//! The laptop-side Cloud / vault RPCs through the engine's real dispatch
//! (docs/design/cloud-device.md, "Engine changes → Laptop side"): unavailable
//! without an edge (no network call), and acting as the user against the edge
//! when one is configured. Never relay-forwarded.

use std::sync::{Arc, Mutex};

use halterio_engine::{EdgeConfig, EngineCore, HarnessId, default_registry};
use halterio_proto::{
    CLOUD_NOT_OFFERED, CLOUD_PROVIDER_NEEDED, CloudProviders, CloudState, CloudStatus, VaultStatus,
};
use halterio_rpc::{memory_client, methods};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Request lines (`METHOD /path`) + their Authorization headers.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// A tiny edge: `GET /cloud/{org}` and `GET /vault/{org}` answer; everything
/// else (the workspace's room dials included) is a 404.
async fn mock_edge() -> (String, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = head.lines().next().unwrap_or("").to_string();
                let mut parts = line.split_whitespace();
                let request = format!(
                    "{} {}",
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or("")
                );
                let authorization = head.lines().find_map(|l| {
                    l.split_once(':')
                        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                        .map(|(_, value)| value.trim().to_string())
                });
                let (status, body) = if request.starts_with("GET /cloud/") {
                    // The edge says whether the account is offered Cloud.
                    (
                        "200 OK",
                        r#"{"state":"ready","deviceId":"cloud-abc","available":true}"#,
                    )
                } else if request.starts_with("GET /vault/") {
                    (
                        "200 OK",
                        r#"{"connections":[],"devices":[],"available":true}"#,
                    )
                } else {
                    (
                        "404 Not Found",
                        r#"{"error":"not_found","message":"no route"}"#,
                    )
                };
                log.lock().unwrap().push((request, authorization));
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn cloud_rpcs_without_an_edge_are_unavailable_and_offline() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = memory_client(core.rpc_service());

    let status: CloudStatus = client
        .call_as(methods::CLOUD_STATUS, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(status.state, CloudState::Off);
    assert!(!status.available);
    // Lifecycle calls answer the same way instead of failing.
    let enabled: CloudStatus = client
        .call_as(methods::CLOUD_ENABLE, serde_json::json!({}))
        .await
        .unwrap();
    assert!(!enabled.available);
    let providers: CloudProviders = client
        .call_as(methods::CLOUD_PROVIDERS, serde_json::Value::Null)
        .await
        .unwrap();
    assert!(!providers.available);
    let vault: VaultStatus = client
        .call_as(methods::VAULT_STATUS, serde_json::json!({}))
        .await
        .unwrap();
    assert!(!vault.available);
    // The setting is the edge's to keep: nothing to set it on.
    assert!(
        client
            .call(
                methods::SET_CLOUD_USE,
                serde_json::json!({ "maxRunning": 4 }),
            )
            .await
            .is_err()
    );

    // Subscription logins can no longer be sent to the vault at all.
    for method in ["VaultConnectCodex", "VaultConnectClaude"] {
        let error = client
            .call(
                method,
                serde_json::json!({ "authorizedDevices": ["cloud-1"] }),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.to_lowercase().contains("unknown method"),
            "{method}: {error}"
        );
    }
    assert!(
        client
            .call(
                methods::VAULT_PUT_API_KEY,
                serde_json::json!({ "provider": "anthropic-key", "key": "sk-1" }),
            )
            .await
            .is_err()
    );
    // Bad params are rejected as such.
    assert!(
        client
            .call(
                methods::VAULT_PUT_API_KEY,
                serde_json::json!({ "provider": "nope", "key": "sk-1" }),
            )
            .await
            .is_err()
    );
    core.shutdown().await;
}

#[tokio::test]
async fn cloud_rpcs_reach_the_edge_as_the_user_and_are_never_forwarded() {
    let (edge_url, seen) = mock_edge().await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    let client = memory_client(core.rpc_service());

    // A targetDeviceId is ignored: these act for THIS runtime's user only
    // (no peer links exist here, so a forward would have failed).
    let status: CloudStatus = client
        .call_as(
            methods::CLOUD_STATUS,
            serde_json::json!({ "targetDeviceId": "some-other-device" }),
        )
        .await
        .unwrap();
    assert_eq!(status.state, CloudState::Ready);
    assert_eq!(status.device_id.as_deref(), Some("cloud-abc"));
    assert!(status.available);
    let vault: VaultStatus = client
        .call_as(methods::VAULT_STATUS, serde_json::json!({}))
        .await
        .unwrap();
    assert!(vault.available);

    let org = core.workspace.org_id().to_string();
    let seen = seen.lock().unwrap().clone();
    for path in [format!("GET /cloud/{org}"), format!("GET /vault/{org}")] {
        let (_, authorization) = seen
            .iter()
            .find(|(request, _)| *request == path)
            .unwrap_or_else(|| panic!("{path} not called: {seen:?}"));
        assert_eq!(authorization.as_deref(), Some("Bearer dev-user"));
    }
    core.shutdown().await;
}

/// A scripted edge: `respond(request line, body)` → (status, JSON body).
/// Records every request line + body.
type Requests = Arc<Mutex<Vec<(String, String)>>>;

async fn scripted_edge(
    respond: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
) -> (String, Requests) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Requests = Arc::default();
    let log = seen.clone();
    let respond = Arc::new(respond);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            let respond = respond.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 16 * 1024];
                // Read the head, then exactly content-length body bytes.
                let (head, mut body) = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break (
                            String::from_utf8_lossy(&buf[..at]).to_string(),
                            buf[at + 4..].to_vec(),
                        );
                    }
                };
                let length = head
                    .lines()
                    .find_map(|l| {
                        l.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while body.len() < length {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..n]);
                }
                let line = head.lines().next().unwrap_or("").to_string();
                let mut parts = line.split_whitespace();
                let request = format!(
                    "{} {}",
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or("")
                );
                let body = String::from_utf8_lossy(&body).to_string();
                let (status, reply) = respond(&request, &body);
                log.lock().unwrap().push((request, body));
                let response = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (url, seen)
}

/// The edge's side of Cloud (and the vault's GitHub reads), enough for the
/// engine.
fn cloud_edge(request: &str, _body: &str) -> (u16, String) {
    if request.starts_with("GET ") && request.contains("/github/repos") {
        return (
            200,
            r#"{"repos":[{"fullName":"acme/app","cloneUrl":"https://github.com/acme/app.git","defaultBranch":"main","private":true,"pushedAt":1}]}"#
                .into(),
        );
    }
    if request.starts_with("GET ") && request.contains("/github/branches?repo=acme%2Fapp") {
        return (200, r#"{"branches":["dev","main","feature/x"]}"#.into());
    }
    if request.starts_with("GET ") && request.ends_with("/computers") {
        return (200, r#"{"computers":[],"limit":4}"#.into());
    }
    // The connected provider has sandboxes only.
    if request.starts_with("POST ") && request.ends_with("/computers") {
        return (
            402,
            r#"{"error":"provider_not_connected","message":"Railway doesn’t run Cloud computers."}"#
                .into(),
        );
    }
    if request.starts_with("GET ") && request.ends_with("/providers") {
        return (
            200,
            r#"{"providers":[
                {"id":"boat","name":"Boat","uses":["computers","sandboxes"]},
                {"id":"railway","name":"Railway","uses":["sandboxes"]}
            ],"connections":[{"id":"cx-1","provider":"railway"}]}"#
                .into(),
        );
    }
    if request.starts_with("GET /cloud/") {
        return (
            200,
            r#"{"state":"ready","deviceId":"cloud-acct","awakeSessions":0,"maxAwakeSessions":5,"available":true}"#
                .into(),
        );
    }
    (404, r#"{"error":"not_found","message":"no route"}"#.into())
}

/// `Mutate createChat` with `body`'s fields.
async fn create(
    client: &halterio_rpc::RpcClient,
    body: serde_json::Value,
) -> Result<serde_json::Value, halterio_rpc::RpcError> {
    let mut op = serde_json::json!({ "op": "createChat" });
    op.as_object_mut()
        .unwrap()
        .extend(body.as_object().unwrap().clone());
    client
        .call_as::<serde_json::Value>(methods::MUTATE, op)
        .await
}

/// A project on this computer (`git` stamped by its owner, as SpacesSync
/// would), optionally with a GitHub origin.
async fn local_project(
    core: &EngineCore,
    client: &halterio_rpc::RpcClient,
    dir: &std::path::Path,
    space_id: &str,
    github_repo: Option<&str>,
) {
    let path = dir.join(space_id);
    std::fs::create_dir_all(&path).unwrap();
    client
        .call_as::<serde_json::Value>(
            methods::MUTATE,
            serde_json::json!({ "op": "createSpace", "spaceId": space_id,
                "deviceId": core.workspace.device_id(), "path": path, "gitDetected": true }),
        )
        .await
        .unwrap();
    core.workspace
        .set_space_git(space_id, true, None, None, github_repo)
        .unwrap();
}

/// HC11: a new Cloud chat runs on the person's Cloud computer, never on a
/// machine of its own (`cloud_computer_chats.rs` has the computer). Chats on
/// the old per-chat machines keep working: a side chat shares its parent's.
#[tokio::test]
async fn cloud_chats_never_get_a_machine_of_their_own() {
    let (edge_url, seen) = scripted_edge(cloud_edge).await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    let client = memory_client(core.rpc_service());
    local_project(&core, &client, dir.path(), "sp-app", Some("acme/app")).await;

    // No Cloud computer, and nothing that could run one: refused, saying
    // what to do; no row, no machine.
    let failed = create(
        &client,
        serde_json::json!({ "chatId": "chat-1", "spaceId": "sp-app", "cloud": true,
            "firstComputer": {} }),
    )
    .await
    .unwrap_err();
    assert!(
        halterio_proto::needs_cloud_provider(&failed.to_string()),
        "{failed}"
    );
    assert!(core.workspace.chat("chat-1").unwrap().is_none());

    // A chat already on an old Cloud machine: its side chat shares the
    // machine (and files), as before.
    core.workspace
        .create_chat_hosted(
            "old-cloud",
            Some("sp-app"),
            None,
            Some("cloud-s-old"),
            None,
            Some("/home/user/app".into()),
            None,
        )
        .unwrap();
    create(
        &client,
        serde_json::json!({
        "chatId": "side-1", "spaceId": "sp-app", "parentChatId": "old-cloud" }),
    )
    .await
    .unwrap();
    let side = core.workspace.chat("side-1").unwrap().unwrap();
    assert_eq!(side.device_id, "cloud-s-old");
    assert_eq!(side.cwd.as_deref(), Some("/home/user/app"));

    // Without Cloud picked, the same project runs here.
    create(
        &client,
        serde_json::json!({ "chatId": "chat-local", "spaceId": "sp-app" }),
    )
    .await
    .unwrap();
    assert_eq!(
        core.workspace
            .chat("chat-local")
            .unwrap()
            .unwrap()
            .device_id,
        core.workspace.device_id()
    );

    let sessions = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(request, _)| request.starts_with("POST ") && request.ends_with("/sessions"))
        .count();
    assert_eq!(sessions, 0, "no Cloud session machine was asked for");
    core.shutdown().await;
}

/// With no cloud provider connected a Cloud chat is refused at once (where
/// the edge has none to connect, without sending anyone to), and connecting
/// or disconnecting one here is what the sandbox tools read next,
/// whatever this engine remembered.
#[tokio::test]
async fn a_cloud_chat_and_the_sandbox_tools_follow_the_connected_provider() {
    let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let on = connected.clone();
    let offered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let offers = offered.clone();
    let (edge_url, seen) = scripted_edge(move |request, body| {
        use std::sync::atomic::Ordering::SeqCst;
        let answer = |body: &str| (200, body.to_string());
        let nothing_connected = (
            503,
            r#"{"error":"unavailable","reason":"provider_not_connected"}"#.to_string(),
        );
        let boat = r#""providers":[{"id":"boat","name":"Boat","uses":["computers","sandboxes"]}]"#;
        let list = |connections: &str| answer(&format!("{{{boat},\"connections\":[{connections}]}}"));
        if request.starts_with("PUT ") && request.ends_with("/providers/boat") {
            assert_eq!(body, r#"{"key":"boat_1"}"#);
            on.store(true, SeqCst);
            return list(r#"{"id":"cx-1","provider":"boat"}"#);
        }
        if request.starts_with("DELETE ") && request.ends_with("/providers/boat") {
            on.store(false, SeqCst);
            return list("");
        }
        if !request.starts_with("GET /cloud/") {
            return (404, r#"{"error":"not_found"}"#.into());
        }
        match (request.rsplit('/').next().unwrap(), on.load(SeqCst)) {
            ("computers" | "sandboxes", false) => nothing_connected,
            ("sandboxes", true) => answer(r#"{"sandboxes":[],"limit":16,"sessionLimit":8}"#),
            ("providers", _) if offers.load(SeqCst) => list(""),
            ("providers", _) => answer(r#"{"providers":[],"connections":[],"defaults":{}}"#),
            (_, false) => answer(r#"{"state":"off","available":false,"provider":"none"}"#),
            (_, true) => answer(r#"{"state":"ready","available":true,"provider":"connected"}"#),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    let client = memory_client(core.rpc_service());
    local_project(&core, &client, dir.path(), "sp-app", None).await;

    let refused = || async {
        create(
            &client,
            serde_json::json!({ "chatId": "chat-1", "spaceId": "sp-app", "cloud": true }),
        )
        .await
        .unwrap_err()
        .to_string()
    };
    assert_eq!(refused().await, CLOUD_NOT_OFFERED);
    seen.lock().unwrap().clear();
    offered.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refused().await, CLOUD_PROVIDER_NEEDED);
    let reads = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(request, _)| request.ends_with("/computers"))
        .count();
    assert_eq!(reads, 1, "not asked again and again");

    create(
        &client,
        serde_json::json!({ "chatId": "chat-local", "spaceId": "sp-app" }),
    )
    .await
    .unwrap();
    client
        .call(
            methods::SET_CLOUD_SANDBOX_SETTINGS,
            serde_json::json!({ "localSessions": true }),
        )
        .await
        .unwrap();
    let tools = || async {
        client
            .call(
                methods::CLOUD_SANDBOX_TOOLS,
                serde_json::json!({ "chatId": "chat-local" }),
            )
            .await
            .unwrap()["available"]
            .clone()
    };
    assert_eq!(tools().await, false);
    let list: CloudProviders = client
        .call_as(
            methods::CLOUD_PROVIDER_PUT_KEY,
            serde_json::json!({ "provider": "boat", "key": "boat_1" }),
        )
        .await
        .unwrap();
    assert!(list.available);
    assert_eq!(tools().await, true);
    client
        .call(
            methods::CLOUD_PROVIDER_DISCONNECT,
            serde_json::json!({ "provider": "boat" }),
        )
        .await
        .unwrap();
    assert_eq!(tools().await, false);
    core.shutdown().await;
}

#[tokio::test]
async fn cloud_branches_are_github_branches_default_first() {
    let (edge_url, seen) = scripted_edge(cloud_edge).await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    let client = memory_client(core.rpc_service());
    let refs: Vec<halterio_proto::RepoRef> = client
        .call_as(
            methods::LIST_CLOUD_BRANCHES,
            serde_json::json!({ "repo": "acme/app", "defaultBranch": "main" }),
        )
        .await
        .unwrap();
    let names: Vec<(&str, bool)> = refs.iter().map(|r| (r.name.as_str(), r.current)).collect();
    assert_eq!(
        names,
        [("main", true), ("dev", false), ("feature/x", false)]
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|(r, _)| !r.contains("/device/"))
    );
    core.shutdown().await;
}

#[tokio::test]
async fn catalogs_for_cloud_devices_are_answered_here() {
    let (edge_url, seen) = scripted_edge(cloud_edge).await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    core.workspace.upsert_device_row(&halterio_proto::Device {
        id: "cloud-acct".into(),
        name: "Cloud".into(),
        platform: "cloud".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: vec![halterio_proto::CLOUD_ACCOUNT_CAPABILITY.into()],
    });
    let client = memory_client(core.rpc_service());

    // Harnesses for any Cloud device: Codex and Claude Code, both usable
    // there, without dialing anything (no peer links exist here).
    for target in ["cloud-acct", "cloud-s-chat-1"] {
        let harnesses: Vec<serde_json::Value> = client
            .call_as(
                methods::LIST_HARNESSES,
                serde_json::json!({ "targetDeviceId": target }),
            )
            .await
            .unwrap();
        let ids: Vec<&str> = harnesses.iter().filter_map(|h| h["id"].as_str()).collect();
        assert_eq!(ids.len(), 2, "{harnesses:?}");
        assert!(
            ids.contains(&"codex") && ids.contains(&"claude-code"),
            "{ids:?}"
        );
        assert!(harnesses.iter().all(|h| h["installed"] == true));
    }
    let refused = client
        .call_as::<serde_json::Value>(
            methods::LIST_MODELS,
            serde_json::json!({ "targetDeviceId": "cloud-acct", "harness": "mock" }),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("Codex and Claude Code only"),
        "{refused}"
    );

    // The logical device has no engine: anything else fails fast.
    let folders = client
        .call_as::<serde_json::Value>(
            methods::LIST_FOLDERS,
            serde_json::json!({ "targetDeviceId": "cloud-acct", "path": "/" }),
        )
        .await
        .unwrap_err();
    assert!(folders.to_string().contains("isn't a machine"), "{folders}");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|(r, _)| !r.contains("/device/"))
    );
    core.shutdown().await;
}

/// Deleting a Cloud chat deletes its machine; deleting any other chat
/// touches no Cloud session.
#[tokio::test]
async fn deleting_a_cloud_chat_deletes_its_machine() {
    let (edge_url, seen) = mock_edge().await;
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        Some(EdgeConfig::with_static_token(edge_url, "dev-user")),
    )
    .unwrap();
    let client = memory_client(core.rpc_service());
    let cwd = dir.path().display().to_string();
    for (chat, device) in [
        ("cloud-chat", "cloud-session-1".to_string()),
        ("mac-chat", core.workspace.device_id().to_string()),
    ] {
        core.workspace
            .create_chat(chat, None, Some(&device), None, Some(cwd.clone()))
            .unwrap();
    }
    let org = core.workspace.org_id().to_string();
    let deletes = |seen: &Seen| {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|(request, _)| request.starts_with("DELETE "))
            .map(|(request, _)| request.clone())
            .collect::<Vec<_>>()
    };

    for chat in ["mac-chat", "cloud-chat"] {
        client
            .call_as::<serde_json::Value>(
                methods::MUTATE,
                serde_json::json!({ "op": "deleteChat", "chatId": chat }),
            )
            .await
            .unwrap();
    }
    let expected = format!("DELETE /cloud/{org}/sessions/cloud-chat");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !deletes(&seen).contains(&expected) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{expected} not called: {:?}", deletes(&seen)));
    assert_eq!(
        deletes(&seen),
        vec![expected],
        "only the Cloud chat's machine"
    );
    core.shutdown().await;
}

/// A chat hosted by an engine that can't switch provider (a Cloud machine
/// on an older build) keeps its provider: the switch is refused here rather
/// than handing the new provider the old one's session id.
#[tokio::test]
async fn provider_switch_is_refused_for_a_host_that_cannot_switch() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        dir.path(),
        Arc::new(default_registry()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = memory_client(core.rpc_service());
    let config =
        |harness: &str| serde_json::json!({ "harness": harness, "sandbox": "workspace-write" });
    let cwd = dir.path().display().to_string();
    for (chat, device) in [
        ("old-host-chat", "cloud-old-machine".to_string()),
        ("own-chat", core.workspace.device_id().to_string()),
    ] {
        core.workspace
            .create_chat(
                chat,
                None,
                Some(&device),
                Some(serde_json::from_value(config("claude-code")).unwrap()),
                Some(cwd.clone()),
            )
            .unwrap();
    }
    let switch = |chat: &str, harness: &str| {
        client.call_as::<serde_json::Value>(
            methods::MUTATE,
            serde_json::json!({ "op": "setChatConfig", "chatId": chat, "config": config(harness) }),
        )
    };
    let refused = switch("old-host-chat", "codex")
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("newer Halterio"), "{refused}");
    // The same provider (a model or effort change) still goes through.
    switch("old-host-chat", "claude-code").await.unwrap();
    // This engine hosts its own chats and switches them.
    switch("own-chat", "codex").await.unwrap();
    core.shutdown().await;
}
