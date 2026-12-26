//! Mesh M5 (docs/design/mesh.md): `create_chat { worktree: true }` for a
//! project on another device. Engine A's MCP server queues the side chat's
//! first Run with a `WorktreeSpec` for B's project; the Run travels to B
//! through B's device-room relay, and B makes the worktree on its own disk,
//! runs there and stamps the chat's cwd and `halterio/<name>` branch. The
//! parent on A is told to bring the branch over with git (its report and
//! `handBack`), `get_chat`'s checkout is read on B, and `archive_chat {
//! remove_worktree }` removes the worktree on B.
//!
//! The device room is the same minimal in-memory stand-in for the edge's
//! device room as in `device_routing.rs` (route client→host with `from`
//! stamped, host→client by `to`). The Direct Link half of M5 is
//! `remote_link.rs`'s `a_paired_computer_makes_a_worktree_on_the_host`.

// tungstenite's `accept_hdr_async` callback signature fixes the Err type as a full
// `Response`: its size is not ours to shrink.
#![allow(clippy::result_large_err)]

#[path = "support/older_apps.rs"]
mod older_apps;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use futures::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use halterio_rpc::{
    DeviceFrameHeader, LinkCache, LinkCacheConfig, StaticToken, decode_device_frame,
    encode_device_frame, methods,
};
use serde_json::json;

/// Bounds every wait; a passing run takes a few seconds (the parent's report
/// is coalesced for two).
const WAIT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Minimal in-memory device room (as in device_routing.rs)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RelayState {
    host: Option<mpsc::UnboundedSender<Vec<u8>>>,
    clients: HashMap<String, mpsc::UnboundedSender<Vec<u8>>>,
}

async fn fake_device_room() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind relay");
    let url = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    let state = Arc::new(Mutex::new(RelayState::default()));
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let state = state.clone();
            tokio::spawn(async move {
                let mut uri = String::new();
                let Ok(ws) = tokio_tungstenite::accept_hdr_async(
                    stream,
                    |req: &WsRequest, res: WsResponse| {
                        uri = req.uri().to_string();
                        Ok(res)
                    },
                )
                .await
                else {
                    return;
                };
                let query = uri.split_once('?').map(|(_, q)| q).unwrap_or("");
                let is_host = query.contains("role=host");
                let conn_id = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("connId="))
                    .unwrap_or("anon")
                    .to_string();
                let (mut sink, mut ws_stream) = ws.split();
                let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
                {
                    let mut st = state.lock().expect("lock");
                    if is_host {
                        st.host = Some(tx);
                    } else {
                        st.clients.insert(conn_id.clone(), tx);
                    }
                }
                let writer = tokio::spawn(async move {
                    while let Some(bytes) = rx.recv().await {
                        if sink.send(WsMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                });
                while let Some(Ok(message)) = ws_stream.next().await {
                    let WsMessage::Binary(bytes) = message else {
                        continue;
                    };
                    let Ok((header, payload)) = decode_device_frame(&bytes) else {
                        break;
                    };
                    let st = state.lock().expect("lock");
                    if is_host {
                        let Some(to) = header.to else { continue };
                        if let Some(client) = st.clients.get(&to) {
                            let stripped = DeviceFrameHeader::new(header.s, header.k);
                            let _ = client
                                .send(encode_device_frame(&stripped, &payload).expect("encode"));
                        }
                    } else if let Some(host) = &st.host {
                        let mut routed = DeviceFrameHeader::new(header.s, header.k);
                        routed.from = Some(conn_id.clone());
                        let _ = host.send(encode_device_frame(&routed, &payload).expect("encode"));
                    }
                }
                writer.abort();
            });
        }
    });
    (url, task)
}

// ---------------------------------------------------------------------------
// Engines
// ---------------------------------------------------------------------------

/// Completes every turn at once, in the folder it was started in, and records
/// that folder.
struct InFolder {
    id: HarnessId,
    cwds: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for InFolder {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "In folder"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.cwds.lock().unwrap().push(request.cwd.clone());
        Ok(futures::stream::iter([
            Ok(AgentEvent::SessionStarted {
                harness: self.id,
                model: "in-folder-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "hs-wt".into(),
                assistant_message_id: "a-1".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "fixed it in my worktree".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("hs-wt".into()),
            }),
        ])
        .boxed())
    }
}

fn registry(id: HarnessId, cwds: &Arc<Mutex<Vec<String>>>) -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(InFolder {
        id,
        cwds: cwds.clone(),
    }));
    Arc::new(registry)
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

async fn eventually<T, F, Fut>(what: &str, mut probe: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(found) = probe().await {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The text of `chat`'s user entries on `core`.
fn user_texts(core: &EngineCore, chat: &str) -> Vec<String> {
    let entries = core
        .doc_host
        .open(chat)
        .ok()
        .and_then(|handle| handle.doc().read_entries().ok())
        .unwrap_or_default();
    entries
        .iter()
        .filter(|entry| entry.role == MessageRole::User)
        .map(|entry| {
            entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_side_chat_on_another_device_gets_its_worktree_there() {
    let (relay_url, relay) = fake_device_room().await;
    let dirs = tempfile::tempdir().unwrap();
    let root = dirs.path().canonicalize().unwrap();

    // A: the parent's engine, where the agent's MCP server runs.
    let a_dir = root.join("a");
    std::fs::create_dir_all(&a_dir).unwrap();
    std::fs::write(a_dir.join("device-id"), "device-a").unwrap();
    let a_runs = Arc::new(Mutex::new(Vec::new()));
    let a = EngineCore::assemble(
        &a_dir,
        registry(HarnessId::Mock, &a_runs),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    // B: the project's engine. Mock is kept out of production catalogs, so
    // B offers a scripted Codex, as in device_routing.rs.
    let b_dir = root.join("b");
    std::fs::create_dir_all(&b_dir).unwrap();
    std::fs::write(b_dir.join("device-id"), "device-b").unwrap();
    // This file's links are plaintext, as an app from before 0.10 opens them.
    older_apps::allow(&b_dir);
    let b_runs = Arc::new(Mutex::new(Vec::new()));
    let profile = halterio_engine::EngineProfile::development(&b_dir, "dev-org", "dev-user");
    let b = EngineCore::assemble_with_profile(
        profile,
        registry(HarnessId::Codex, &b_runs),
        HarnessId::Codex,
        None,
    )
    .unwrap();
    let registry = halterio_sync::registry::mock_server::MockRegistryServer::start().await;
    a.workspace.connect_registry_url(&registry.url());
    b.workspace.connect_registry_url(&registry.url());
    let host = b.start_host_relay(&relay_url);
    let mut config = LinkCacheConfig::new(relay_url, Arc::new(StaticToken("test-user".into())));
    config.probe_timeout = Duration::from_secs(5);
    a.set_links(LinkCache::new(config));

    // B's project: a git repository on B's disk, its worktrees under a
    // folder of B's choosing.
    let repo = root.join("b-project");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("upload.rs"), "fn upload() {}\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial"]);
    let b_worktrees = root.join("b-worktrees");
    halterio_rpc::memory_client(b.rpc_service())
        .call(
            methods::SET_WORKTREE_SETTINGS,
            json!({ "useCustomDirectory": true, "customDirectory": b_worktrees }),
        )
        .await
        .unwrap();
    b.workspace
        .create_space(
            "b-project",
            "device-b",
            repo.to_str().unwrap(),
            Some("Uploads".into()),
            true,
        )
        .unwrap();

    // The parent: a chat on A, whose agent speaks through A's MCP server.
    a.workspace
        .create_chat("coordinator", None, Some("device-a"), None, None)
        .unwrap();
    a.workspace
        .rename_chat("coordinator", "Coordinator")
        .unwrap();
    let tools = Tools::new(Arc::new(Halterio::with_client(
        halterio_rpc::memory_client(a.rpc_service()),
        Origin {
            chat_id: Some("coordinator".into()),
            device_id: Some("device-a".into()),
        },
    )));
    let b_name = eventually("A to see B's project and agents", || async {
        let devices = tools.call("list_devices", json!({})).await.ok()?;
        let b_name = devices["devices"]
            .as_array()?
            .iter()
            .find(|device| device["id"] == "device-b")?["name"]
            .as_str()?
            .to_owned();
        let projects = tools
            .call("list_projects", json!({ "device": "device-b" }))
            .await
            .ok()?;
        (projects["projects"].as_array()?.len() == 1).then_some(())?;
        tools
            .call("list_harnesses", json!({ "device": "device-b" }))
            .await
            .ok()?;
        Some(b_name)
    })
    .await;

    let created = tools
        .call(
            "create_chat",
            json!({
                "device": "device-b", "project": "b-project", "harness": "codex",
                "worktree": true, "title": "Fix the upload", "prompt": "fix the upload",
            }),
        )
        .await
        .unwrap();
    let child = created["chatId"].as_str().unwrap().to_owned();
    assert_eq!(created["deviceId"], "device-b", "{created}");
    assert_eq!(created["parentChatId"], "coordinator", "{created}");

    // B made the worktree on its own disk and ran the turn in it.
    let row = eventually("B to stamp the worktree on the chat", || async {
        let row = b.workspace.chat(&child).ok().flatten()?;
        row.branch
            .as_deref()
            .is_some_and(|branch| branch.starts_with("halterio/"))
            .then_some(row)
    })
    .await;
    let cwd = PathBuf::from(row.cwd.clone().expect("cwd stamped"));
    let branch = row.branch.clone().unwrap();
    assert!(
        cwd.starts_with(&b_worktrees),
        "the worktree is in B's worktree folder: {cwd:?}"
    );
    assert!(
        cwd.join(".git").is_file(),
        "a linked worktree has a .git file"
    );
    assert_eq!(git(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"]), branch);
    assert!(
        git(&repo, &["branch", "--list", &branch]).contains(&branch),
        "the branch is in B's repository"
    );
    eventually("the turn on B", || async {
        b_runs
            .lock()
            .unwrap()
            .iter()
            .any(|run| PathBuf::from(run) == cwd)
            .then_some(())
    })
    .await;
    assert!(
        a.sessions.session_status(&child).is_none(),
        "A must not run the side chat"
    );
    assert_eq!(
        git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main",
        "B's own checkout stays on its branch"
    );
    // A sees the same stamp through sync, which its MCP server reads.
    eventually("A to see the branch", || async {
        let row = a.workspace.chat(&child).ok().flatten()?;
        (row.branch.as_deref() == Some(branch.as_str())).then_some(())
    })
    .await;

    // The parent's report says to bring the branch over with git.
    let report = eventually("the report to the parent on A", || async {
        user_texts(&a, "coordinator")
            .into_iter()
            .find(|text| text.contains("[Report from a Halterio side chat you started"))
    })
    .await;
    let remote = format!("Its work is on {branch}, in a worktree of its own on {b_name}");
    assert!(report.contains(&remote), "{report}");
    assert!(report.contains(&format!("push {branch}")), "{report}");

    // So does the wait's handBack.
    let waited = tools
        .call(
            "wait_for_turn",
            json!({ "chat": child, "timeout_secs": 10 }),
        )
        .await
        .unwrap();
    assert_eq!(waited["turn"]["outcome"], "completed", "{waited}");
    let hand_back = waited["turn"]["handBack"].as_str().unwrap();
    assert!(hand_back.starts_with(&remote), "{hand_back}");
    assert!(
        !hand_back.contains("Merge what you need with git in your checkout"),
        "{hand_back}"
    );

    // get_chat's checkout is read on B.
    let got = tools
        .call("get_chat", json!({ "chat": child }))
        .await
        .unwrap();
    assert_eq!(got["checkout"]["kind"], "worktree", "{got}");
    assert_eq!(got["checkout"]["branch"], branch.as_str(), "{got}");

    // Archiving with remove_worktree removes it on B.
    let archived = tools
        .call(
            "archive_chat",
            json!({ "chat": child, "remove_worktree": true }),
        )
        .await
        .unwrap();
    assert_eq!(archived["archived"], true, "{archived}");
    assert!(!cwd.exists(), "the worktree is gone from B's disk");
    assert!(
        git(&repo, &["branch", "--list", &branch]).is_empty(),
        "and so is its branch"
    );

    a.shutdown().await;
    b.shutdown().await;
    drop(host);
    relay.abort();
}
