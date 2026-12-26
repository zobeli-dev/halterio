//! HC11: a "Cloud" chat runs on the person's Cloud computer (a paired Direct
//! Link host), with its agents, in a worktree of its clone of the project's
//! repository; never on a machine of its own.
//!
//! A real host engine plays the Cloud computer, and a second engine, signed
//! in to a scripted edge that lists that host as the account's computer, is
//! the person's laptop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use halterio_engine::{EdgeConfig, EngineCore, HarnessId, default_registry};
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(20);

async fn within<F: std::future::Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(WAIT, future)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

async fn wait_for<T>(
    stream: &mut mpsc::Receiver<Value>,
    what: &str,
    mut found: impl FnMut(&Value) -> Option<T>,
) -> T {
    within(what, async {
        loop {
            let item = stream
                .recv()
                .await
                .unwrap_or_else(|| panic!("stream ended waiting for {what}"));
            if let Some(found) = found(&item) {
                return found;
            }
        }
    })
    .await
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The edge as the laptop needs it: the account's Cloud computers (the host,
/// once its device id is known). Everything else is "not here".
async fn edge(computer: Arc<Mutex<Option<String>>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let computer = computer.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 16 * 1024];
                let head = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&buf[..at]).to_string();
                    }
                };
                let line = head.lines().next().unwrap_or("").to_string();
                let (status, reply) = if line.starts_with("GET ") && line.contains("/computers ") {
                    let device = computer.lock().unwrap().clone();
                    let list = match device {
                        Some(device) => json!({
                            "computers": [{
                                "id": "cc-1", "name": "Cloud computer", "state": "ready",
                                "machine": "default", "createdAt": 1, "deviceId": device,
                            }],
                            "limit": 1,
                        }),
                        None => json!({ "computers": [], "limit": 1 }),
                    };
                    (200, list.to_string())
                } else if line.starts_with("POST ") && line.contains("/computers ") {
                    // The person's cloud provider won't make one.
                    (
                        402,
                        r#"{"error":"provider_refused","message":"Boat needs a payment method."}"#
                            .to_string(),
                    )
                } else {
                    (
                        404,
                        r#"{"error":"not_found","message":"no route"}"#.to_string(),
                    )
                };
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
    url
}

struct Engine {
    _dir: tempfile::TempDir,
    core: EngineCore,
    local: RpcClient,
}

/// The laptop gets the usual agents; the computer only the mock, so which
/// agents it can run never depends on what this machine has signed in.
async fn engine(edge: Option<String>) -> Engine {
    let dir = tempfile::tempdir().unwrap();
    let registry = if edge.is_some() {
        default_registry()
    } else {
        let registry = halterio_engine::registry::HarnessRegistry::new();
        registry.register(Arc::new(halterio_harness::mock::MockHarness {
            script: vec![
                halterio_proto::AgentEvent::TextDelta {
                    text: "done".into(),
                },
                halterio_proto::AgentEvent::Done {
                    status: halterio_proto::DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                },
            ],
        }));
        registry
    };
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        edge.map(|url| EdgeConfig::with_static_token(url, "dev-user")),
    )
    .unwrap();
    core.start_remote_access().await;
    let local = halterio_rpc::memory_client(core.rpc_service());
    Engine {
        _dir: dir,
        core,
        local,
    }
}

/// Pair `controller` with `host` (approved on the host with what it suggests).
async fn pair(controller: &Engine, host: &Engine) {
    let status = host
        .local
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
        )
        .await
        .unwrap();
    assert_eq!(status["listening"], true, "{status}");
    let offer = host
        .local
        .call(methods::BEGIN_PAIRING, json!({}))
        .await
        .unwrap();
    let mut events = controller
        .local
        .subscribe(methods::ADD_REMOTE_HOST, json!({ "link": offer["uri"] }))
        .await
        .unwrap();
    let approving = async {
        let mut requests = host
            .local
            .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
            .await
            .unwrap();
        let pending = wait_for(&mut requests, "a pairing request", |view| {
            (!view["pending"].is_null()).then(|| view["pending"].clone())
        })
        .await;
        host.local
            .call(
                methods::APPROVE_PAIRING,
                json!({
                    "requestId": pending["requestId"],
                    "scopes": pending["suggestedScopes"],
                    "fingerprintConfirmed": pending["confirmFingerprint"],
                }),
            )
            .await
            .unwrap()
    };
    let collecting = async {
        while let Some(event) = events.recv().await {
            if event["event"] != "waiting" {
                return event;
            }
        }
        panic!("pairing stream ended");
    };
    let (paired, _) = within("pairing", async { tokio::join!(collecting, approving) }).await;
    assert_eq!(paired["event"], "paired", "{paired}");
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_chat_runs_on_the_cloud_computer_in_a_worktree_of_its_clone() {
    let computer: Arc<Mutex<Option<String>>> = Arc::default();
    let laptop = engine(Some(edge(computer.clone()).await)).await;
    let host = engine(None).await;

    // The laptop's Cloud project for acme/app.
    let cloud_space = "sp-cloud-app";
    laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createSpace", "spaceId": cloud_space, "deviceId": "cloud-acct",
                "path": "acme/app", "gitDetected": true, "githubRepo": "acme/app" }),
        )
        .await
        .unwrap();

    // No Cloud computer yet: the send the person agreed to tries to set one
    // up, and the edge's refusal says what to do.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-0", "spaceId": cloud_space, "cloud": true,
                "firstComputer": { "provider": "boat" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        halterio_proto::cloud_provider_problem(&refused),
        Some(halterio_proto::CloudProviderProblem::Refused)
    );
    assert!(
        refused.contains("Boat needs a payment method."),
        "{refused}"
    );

    // The account's computer, not yet connected to this laptop.
    *computer.lock().unwrap() = Some(host.core.device_id.clone());
    let refused = laptop
        .local
        .call(methods::RESOLVE_CLOUD_COMPUTER, json!({ "wake": false }))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("Connect it in Settings → Cloud"),
        "{refused}"
    );

    // The computer already has a clone of acme/app (cloned from GitHub, which
    // a local bare repository stands in for).
    let work = tempfile::tempdir().unwrap();
    let bare = work.path().join("app.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let seed = work.path().join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "app\n").unwrap();
    git(&seed, &["add", "."]);
    git(
        &seed,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-m",
            "first",
        ],
    );
    git(&seed, &["push", bare.to_str().unwrap(), "main"]);
    let clone = work.path().join("app");
    git(work.path(), &["clone", bare.to_str().unwrap(), "app"]);
    git(
        &clone,
        &["remote", "set-url", "origin", "git@github.com:acme/app.git"],
    );
    // Not `insteadOf`: `git remote get-url` rewrites by it too, and the
    // computer would then read its project as no GitHub repository's.
    git(
        &clone,
        &[
            "config",
            "core.sshCommand",
            &format!("f() {{ git upload-pack '{}'; }}; f", bare.display()),
        ],
    );
    let host_space = "sp-host-app";
    host.local
        .call(
            methods::MUTATE,
            json!({ "op": "createSpace", "spaceId": host_space, "deviceId": host.core.device_id,
                "path": clone, "gitDetected": true }),
        )
        .await
        .unwrap();
    host.core
        .workspace
        .set_space_git(host_space, true, None, None, Some("acme/app"))
        .unwrap();

    pair(&laptop, &host).await;
    // The laptop sees the computer's project.
    let mut spaces = laptop
        .local
        .subscribe(methods::WATCH_SPACES, json!({}))
        .await
        .unwrap();
    wait_for(&mut spaces, "the computer's project", |rows| {
        rows.as_array()?
            .iter()
            .any(|s| s["id"] == host_space && s["githubRepo"] == "acme/app")
            .then_some(())
    })
    .await;

    let target = laptop
        .local
        .call(methods::RESOLVE_CLOUD_COMPUTER, json!({}))
        .await
        .unwrap();
    assert_eq!(target["deviceId"], host.core.device_id.as_str());
    assert_eq!(target["name"], "Cloud computer");

    // An agent the computer has no sign-in for: refused, saying what to do.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-codex", "spaceId": cloud_space,
                "cloud": true, "config": { "harness": "codex", "sandbox": "workspace-write" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("Codex isn't signed in on Cloud computer"),
        "{refused}"
    );
    assert!(host.core.workspace.chat("chat-codex").unwrap().is_none());

    // Cloud picked in the composer: the chat lives on the computer, in its
    // project for the repository, with a worktree off what GitHub has now.
    let chat_id = uuid::Uuid::new_v4().to_string();
    let placed = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "spaceId": cloud_space, "cloud": true }),
        )
        .await
        .unwrap();
    assert_eq!(placed["deviceId"], host.core.device_id.as_str(), "{placed}");
    assert_eq!(placed["spaceId"], host_space, "{placed}");
    assert_eq!(placed["cwd"], clone.display().to_string(), "{placed}");
    assert_eq!(placed["worktree"]["base"], "origin/HEAD", "{placed}");
    assert_eq!(placed["worktree"]["repoPath"], clone.display().to_string());
    let chat = host
        .core
        .workspace
        .chat(&chat_id)
        .unwrap()
        .expect("the chat is the computer's");
    assert_eq!(chat.space_id.as_deref(), Some(host_space));
    assert!(laptop.core.workspace.chat(&chat_id).unwrap().is_none());

    // Its first run makes the worktree, there.
    let worktree: halterio_proto::WorktreeSpec =
        serde_json::from_value(placed["worktree"].clone()).unwrap();
    let command = serde_json::to_value(halterio_doc::SessionCommandPayload::Run {
        request: halterio_proto::RunRequest {
            account: None,
            mcp: None,
            prompt: "hello".into(),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: clone.display().to_string(),
            sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: Some(worktree),
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap();
    laptop
        .local
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "targetDeviceId": host.core.device_id, "command": command }),
        )
        .await
        .unwrap();
    let cwd = within("the chat's worktree", async {
        loop {
            let chat = host.core.workspace.chat(&chat_id).unwrap().unwrap();
            if let Some(cwd) = chat.cwd.filter(|cwd| *cwd != clone.display().to_string()) {
                return cwd;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(
        std::path::Path::new(&cwd).join("README.md").exists(),
        "{cwd}"
    );

    // A follow-up with an image: the app stages the bytes on the laptop and
    // queues the command straight on the computer, which can't fetch them.
    // The laptop pushes them there (2026-11-10: the computer waited 15
    // minutes and rejected the run, "attachments never arrived").
    let upload_id = uuid::Uuid::new_v4().to_string();
    laptop
        .local
        .call(
            methods::UPLOAD_CHUNK,
            json!({ "uploadId": upload_id, "seq": 0, "data": "cG5nLWJ5dGVz" }),
        )
        .await
        .unwrap();
    laptop
        .local
        .call(
            methods::UPLOAD_COMMIT,
            json!({ "uploadId": upload_id, "fileName": "shot.png" }),
        )
        .await
        .unwrap();
    let pending_ref = format!("pending://{upload_id}/shot.png");
    let command = serde_json::to_value(halterio_doc::SessionCommandPayload::Run {
        request: halterio_proto::RunRequest {
            account: None,
            mcp: None,
            prompt: format!(
                "look\n\nAttached images (local files — open them to view):\n- {pending_ref}"
            ),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.clone(),
            sandbox: halterio_proto::SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: vec![pending_ref.clone()],
            worktree: None,
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap();
    laptop
        .local
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "targetDeviceId": host.core.device_id, "command": command,
                "transfers": [{ "uploadId": upload_id, "fileName": "shot.png" }] }),
        )
        .await
        .unwrap();
    let user_text = within("the image's run on the computer", async {
        loop {
            let entries = host
                .core
                .doc_host
                .open(&chat_id)
                .ok()
                .and_then(|handle| handle.doc().read_entries().ok())
                .unwrap_or_default();
            let completed = entries
                .iter()
                .filter(|e| {
                    e.role == halterio_doc::MessageRole::Assistant
                        && e.status == Some(halterio_doc::MessageStatus::Complete)
                })
                .count();
            let texts: Vec<String> = entries
                .iter()
                .filter(|e| e.role == halterio_doc::MessageRole::User)
                .flat_map(|e| e.parts.iter())
                .filter_map(|part| match part {
                    halterio_doc::MessagePart::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect();
            if completed == 2
                && let Some(text) = texts.iter().find(|t| t.starts_with("look"))
            {
                return text.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert!(!user_text.contains("pending://"), "{user_text}");

    laptop.core.shutdown().await;
    host.core.shutdown().await;
}

/// The edge for the bring-up tests: the account's computers with their
/// lifecycle (a start moves `stopped` to `starting`, which reads `ready` after
/// `polls_to_ready` more reads), a pairing offer the "computer" opened, and
/// the repositories and branches the GitHub App reaches.
#[derive(Default)]
struct EdgeState {
    computers: Vec<Value>,
    polls_to_ready: u32,
    /// The host's `BeginPairing` link, handed out by `…/pair`, and the
    /// device id the computer gets once paired.
    pairing: Option<(String, String)>,
    repos: Vec<Value>,
    /// The next this many reads of the list fail (the edge for a moment).
    failing_reads: u32,
    /// `(method, path)` of every request, in order.
    seen: Vec<(String, String)>,
    /// The vault: `None` isn't deployed (404); `Some(claude)` says whether a
    /// Claude plan or Anthropic key is saved for Cloud.
    vault_claude: Option<bool>,
}

fn edge_reply(state: &mut EdgeState, method: &str, path: &str) -> (u16, Value) {
    state.seen.push((method.to_string(), path.to_string()));
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, segments.as_slice()) {
        ("GET", ["cloud", _, "computers"]) if state.failing_reads > 0 => {
            state.failing_reads -= 1;
            (
                503,
                json!({ "error": "unavailable", "message": "try again" }),
            )
        }
        ("GET", ["cloud", _, "computers"]) => {
            for computer in &mut state.computers {
                if computer["state"] == "starting" || computer["state"] == "provisioning" {
                    if state.polls_to_ready == 0 {
                        computer["state"] = json!("ready");
                    } else {
                        state.polls_to_ready -= 1;
                    }
                }
            }
            (200, json!({ "computers": state.computers, "limit": 2 }))
        }
        ("POST", ["cloud", _, "computers"]) => {
            let n = state.computers.len() + 1;
            let computer = json!({ "id": format!("cc-{n}"), "name": "Cloud computer",
                "state": "provisioning", "machine": "default", "createdAt": n });
            state.computers.push(computer.clone());
            (200, computer)
        }
        ("GET", ["vault", _]) => match state.vault_claude {
            None => (404, json!({ "error": "not_found" })),
            Some(claude) => {
                let connections: Vec<Value> = if claude {
                    vec![json!({ "provider": "anthropic-key", "status": "connected",
                        "updatedAt": 1, "accounts": 1, "hasActive": true })]
                } else {
                    Vec::new()
                };
                (
                    200,
                    json!({ "connections": connections, "available": true }),
                )
            }
        },
        ("POST", ["cloud", _, "computers", id, "start"]) => {
            let Some(computer) = state.computers.iter_mut().find(|c| c["id"] == *id) else {
                return (404, json!({ "error": "not_found" }));
            };
            computer["state"] = json!("starting");
            (200, computer.clone())
        }
        ("POST", ["cloud", _, "computers", id, "pair"]) => {
            let Some((link, device)) = state.pairing.clone() else {
                return (409, json!({ "error": "not_running" }));
            };
            let Some(computer) = state.computers.iter_mut().find(|c| c["id"] == *id) else {
                return (404, json!({ "error": "not_found" }));
            };
            computer["deviceId"] = json!(device);
            (
                200,
                json!({ "link": link, "address": "", "name": computer["name"] }),
            )
        }
        ("GET", ["vault", _, "github", "repos"]) => (200, json!({ "repos": state.repos })),
        ("GET", ["vault", _, "github", "branches"]) => {
            (200, json!({ "branches": ["main", "feature"] }))
        }
        _ => (404, json!({ "error": "not_found", "message": "no route" })),
    }
}

async fn stateful_edge(state: Arc<Mutex<EdgeState>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = state.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 16 * 1024];
                let head = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break String::from_utf8_lossy(&buf[..at]).to_string();
                    }
                };
                let line = head.lines().next().unwrap_or("").to_string();
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("");
                let path = target.split('?').next().unwrap_or("").to_string();
                let (status, reply) = edge_reply(&mut state.lock().unwrap(), &method, &path);
                let reply = reply.to_string();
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
    url
}

/// `acme/{name}` on "GitHub": a bare repository with one commit on `main`,
/// which every clone of `https://github.com/acme/{name}.git` in this process
/// reads instead (`GIT_CONFIG_*`, so the engine's own `git clone` follows it).
fn fake_github_repo(work: &std::path::Path, name: &str) {
    let bare = work.join(format!("{name}.git"));
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    let seed = work.join(format!("{name}-seed"));
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-b", "main"]);
    std::fs::write(seed.join("README.md"), format!("{name}\n")).unwrap();
    git(&seed, &["add", "."]);
    git(
        &seed,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-m",
            "first",
        ],
    );
    git(&seed, &["push", bare.to_str().unwrap(), "main"]);
    // SAFETY: set once, before any engine in this test spawns git; the other
    // tests here never clone `acme/{name}`.
    unsafe {
        std::env::set_var("GIT_CONFIG_COUNT", "1");
        std::env::set_var(
            "GIT_CONFIG_KEY_0",
            format!("url.{}.insteadOf", bare.display()),
        );
        std::env::set_var(
            "GIT_CONFIG_VALUE_0",
            format!("https://github.com/acme/{name}.git"),
        );
    }
}

/// Approve every pairing request `host` gets with every scope, as a Cloud
/// computer's own `halterio remote pair --approve` does.
fn approve_pairings(host: &Engine) {
    let local = halterio_rpc::memory_client(host.core.rpc_service());
    tokio::spawn(async move {
        let mut requests = local
            .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
            .await
            .unwrap();
        while let Some(view) = requests.recv().await {
            let pending = &view["pending"];
            if pending.is_null() {
                continue;
            }
            let _ = local
                .call(
                    methods::APPROVE_PAIRING,
                    json!({
                        "requestId": pending["requestId"],
                        "scopes": ["observe", "drive", "review", "workspace", "terminal",
                            "admin", "cloud"],
                        "fingerprintConfirmed": pending["confirmFingerprint"],
                    }),
                )
                .await;
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_github_repository_with_no_project_is_cloned_on_the_cloud_computer() {
    let state = Arc::new(Mutex::new(EdgeState {
        repos: vec![json!({
            "fullName": "acme/site", "cloneUrl": "https://github.com/acme/site.git",
            "defaultBranch": "main", "private": true, "pushedAt": 2,
        })],
        ..EdgeState::default()
    }));
    let laptop = engine(Some(stateful_edge(state.clone()).await)).await;
    let host = engine(None).await;
    state.lock().unwrap().computers = vec![json!({
        "id": "cc-1", "name": "Cloud computer", "state": "ready", "machine": "default",
        "createdAt": 1, "deviceId": host.core.device_id,
    })];
    let work = tempfile::tempdir().unwrap();
    fake_github_repo(work.path(), "site");
    pair(&laptop, &host).await;

    // What the web app asks the home engine over the account relay: the
    // repositories and their branches. Nothing on the way refuses them.
    let relay = halterio_rpc::memory_client(laptop.core.relay_service());
    let repos = relay
        .call(methods::LIST_GITHUB_REPOS, json!({}))
        .await
        .unwrap();
    assert_eq!(repos["repos"][0]["fullName"], "acme/site", "{repos}");
    let branches = relay
        .call(
            methods::LIST_CLOUD_BRANCHES,
            json!({ "repo": "acme/site", "defaultBranch": "main" }),
        )
        .await
        .unwrap();
    assert_eq!(branches[0]["name"], "main", "{branches}");
    assert_eq!(branches[0]["current"], true, "{branches}");

    // A repository the GitHub App doesn't reach: refused, and no computer is
    // touched for it.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-x", "cloud": true,
                "githubRepo": "acme/secret" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains(
            "Couldn\u{2019}t open acme/secret: the Halterio GitHub App can\u{2019}t reach it"
        ),
        "{refused}"
    );
    assert!(host.core.workspace.chat("chat-x").unwrap().is_none());

    // No project anywhere: the computer clones it, makes it a project, and
    // the chat gets a worktree of the picked branch. Over the relay, as the
    // web app sends it.
    let chat_id = uuid::Uuid::new_v4().to_string();
    let placed = within(
        "the GitHub chat's placement",
        relay.call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "cloud": true,
                "githubRepo": "acme/site", "branch": "main" }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(placed["ok"], true, "{placed}");
    assert_eq!(placed["deviceId"], host.core.device_id.as_str(), "{placed}");
    assert_eq!(placed["worktree"]["base"], "origin/main", "{placed}");
    let cwd = placed["cwd"].as_str().unwrap().to_string();
    assert!(
        std::path::Path::new(&cwd).join("README.md").exists(),
        "{cwd}"
    );
    let space_id = placed["spaceId"].as_str().unwrap().to_string();
    let space = within("the computer's new project", async {
        loop {
            if let Some(space) = host.core.workspace.space(&space_id).unwrap() {
                return space;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    assert_eq!(space.path, cwd);
    let chat = host
        .core
        .workspace
        .chat(&chat_id)
        .unwrap()
        .expect("the chat is the computer's");
    assert_eq!(chat.space_id.as_deref(), Some(space_id.as_str()));

    // The laptop sees the computer's new project for the repository (what
    // the apps' GitHub rows dedupe against). The computer stamps its GitHub
    // repository from the clone's origin; here `GIT_CONFIG_*` rewrites that
    // URL to the bare repository, so it is stamped by hand.
    host.core
        .workspace
        .set_space_git(&space_id, true, None, None, Some("acme/site"))
        .unwrap();
    let mut spaces = laptop
        .local
        .subscribe(methods::WATCH_SPACES, json!({}))
        .await
        .unwrap();
    wait_for(
        &mut spaces,
        "the computer's project for acme/site",
        |rows| {
            rows.as_array()?
                .iter()
                .any(|s| s["id"] == space_id.as_str() && s["githubRepo"] == "acme/site")
                .then_some(())
        },
    )
    .await;

    // The second chat reuses that clone and project.
    let again = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
                "cloud": true, "githubRepo": "ACME/site" }),
        )
        .await
        .unwrap();
    assert_eq!(again["cwd"], cwd.as_str(), "{again}");
    assert_eq!(again["worktree"]["base"], "origin/HEAD", "{again}");

    // `error` from a failed stop or update while it still runs (linked):
    // still used, not refused.
    state.lock().unwrap().computers[0]["state"] = json!("error");
    let still = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
                "cloud": true, "githubRepo": "acme/site" }),
        )
        .await
        .unwrap();
    assert_eq!(still["deviceId"], host.core.device_id.as_str(), "{still}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cloud_computer_that_isnt_up_or_paired_yet_is_started_paired_and_used() {
    let state = Arc::new(Mutex::new(EdgeState {
        polls_to_ready: 2,
        ..EdgeState::default()
    }));
    let laptop = engine(Some(stateful_edge(state.clone()).await)).await;
    let host = engine(None).await;
    state.lock().unwrap().computers = vec![
        // Asleep, and never paired with this laptop.
        json!({ "id": "cc-1", "name": "Cloud computer", "state": "stopped",
            "machine": "default", "createdAt": 1 }),
        json!({ "id": "cc-2", "name": "Cloud computer 2", "state": "error",
            "machine": "default", "createdAt": 2, "error": "the machine didn't boot" }),
    ];

    // A failed computer refuses, saying so.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": "chat-err", "cloud": true,
                "cloudComputerId": "cc-2" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("Couldn\u{2019}t start Cloud computer 2: the machine didn't boot."),
        "{refused}"
    );

    // Only asking where a chat would go never starts or pairs anything.
    let refused = laptop
        .local
        .call(
            methods::RESOLVE_CLOUD_COMPUTER,
            json!({ "wake": false, "cloudComputerId": "cc-1" }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("Connect it in Settings"), "{refused}");
    let seen = state.lock().unwrap().seen.clone();
    assert!(
        !seen
            .iter()
            .any(|(method, path)| method == "POST" && path.starts_with("/cloud/")),
        "nothing started or paired yet: {seen:?}"
    );

    // The computer's pairing offer, which the edge hands out once it runs.
    let status = host
        .local
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
        )
        .await
        .unwrap();
    assert_eq!(status["listening"], true, "{status}");
    let offer = host
        .local
        .call(methods::BEGIN_PAIRING, json!({}))
        .await
        .unwrap();
    state.lock().unwrap().pairing = Some((
        offer["uri"].as_str().unwrap().to_string(),
        host.core.device_id.clone(),
    ));
    approve_pairings(&host);

    // Picked while asleep and unpaired, twice at once (the web and this
    // computer): started once, waited for through two failed reads of the
    // list, paired once, then both chats land on it.
    let chat_id = uuid::Uuid::new_v4().to_string();
    let other_id = uuid::Uuid::new_v4().to_string();
    let send = |id: &str| {
        laptop.local.call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": id, "cloud": true,
                "cloudComputerId": "cc-1" }),
        )
    };
    let (placed, other) = within("two chats on a computer that was asleep", async {
        let first = send(&chat_id);
        let second = async {
            // Once the start is under way, the edge stumbles.
            tokio::time::sleep(Duration::from_millis(300)).await;
            state.lock().unwrap().failing_reads = 2;
            send(&other_id).await
        };
        tokio::join!(first, second)
    })
    .await;
    let placed = placed.unwrap();
    let other = other.unwrap();
    assert_eq!(placed["deviceId"], host.core.device_id.as_str(), "{placed}");
    assert_eq!(other["deviceId"], host.core.device_id.as_str(), "{other}");
    assert!(
        host.core.workspace.chat(&chat_id).unwrap().is_some(),
        "the chat is the computer's"
    );

    // Cleaned up right after placement (the web's cleanup): the delete
    // reaches the computer, named outright or from the placement this
    // engine remembers, before the computer's rows ever showed the chats.
    laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "deleteChat", "chatId": other_id,
                "targetDeviceId": host.core.device_id }),
        )
        .await
        .unwrap();
    assert!(host.core.workspace.chat(&other_id).unwrap().is_none());
    let seen = state.lock().unwrap().seen.clone();
    let posts: Vec<&str> = seen
        .iter()
        .filter(|(method, path)| method == "POST" && path.starts_with("/cloud/"))
        .map(|(_, path)| path.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(posts, ["start", "pair"], "{seen:?}");

    // Now paired and running: the next chat goes straight there, by its
    // device id as well.
    let again = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
                "cloud": true, "deviceId": host.core.device_id }),
        )
        .await
        .unwrap();
    assert_eq!(again["deviceId"], host.core.device_id.as_str(), "{again}");
    // Deleted at once without naming the computer: the placement this
    // engine just made routes it there.
    let third = uuid::Uuid::new_v4().to_string();
    laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": third, "cloud": true,
                "deviceId": host.core.device_id }),
        )
        .await
        .unwrap();
    laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "deleteChat", "chatId": third }),
        )
        .await
        .unwrap();
    assert!(host.core.workspace.chat(&third).unwrap().is_none());
    // An account op naming a host isn't sent on: only chat ops are.
    laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "setMesh", "agents": false,
                "targetDeviceId": host.core.device_id }),
        )
        .await
        .unwrap();
    assert!(!laptop.core.workspace.mesh_settings().agents);
    assert!(host.core.workspace.mesh_settings().agents);
    assert_eq!(
        state
            .lock()
            .unwrap()
            .seen
            .iter()
            .filter(|(method, path)| method == "POST" && path.starts_with("/cloud/"))
            .count(),
        2,
        "no second start or pairing"
    );
}

/// The person's first Cloud chat with no Cloud computer on the account sets
/// one up (once, however many sends race), and Claude Code with nothing to
/// run it there asks for the Claude plan before the computer is waited for.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_cloud_chat_sets_up_a_cloud_computer_and_asks_for_the_claude_plan() {
    let state = Arc::new(Mutex::new(EdgeState {
        polls_to_ready: 2,
        vault_claude: Some(false),
        ..EdgeState::default()
    }));
    let laptop = engine(Some(stateful_edge(state.clone()).await)).await;
    let host = engine(None).await;
    let posts = |state: &Arc<Mutex<EdgeState>>| -> Vec<String> {
        state
            .lock()
            .unwrap()
            .seen
            .iter()
            .filter(|(method, path)| method == "POST" && path.starts_with("/cloud/"))
            .map(|(_, path)| path.clone())
            .collect()
    };

    // An agent's Cloud chat never sets one up.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
                "cloud": true, "agentOrigin": { "chatId": "parent" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("don't have a Cloud computer"), "{refused}");
    assert!(posts(&state).is_empty(), "{:?}", posts(&state));

    // Nor does the person's own that nobody asked them about: the provider
    // bills them for the machine.
    let refused = laptop
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "cloud": true }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(
        halterio_proto::cloud_chats::needs_first_computer(&refused),
        "{refused}"
    );
    assert!(posts(&state).is_empty(), "{:?}", posts(&state));

    // Claude Code, twice at once, with no Claude plan saved for Cloud: one
    // computer is set up, and both sends ask for the plan right away.
    let claude = |id: String| {
        laptop.local.call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": id, "cloud": true,
                "firstComputer": { "provider": "boat" },
                "config": { "harness": "claude-code", "sandbox": "workspace-write" } }),
        )
    };
    let (first, second) = within("two first sends", async {
        tokio::join!(
            claude(uuid::Uuid::new_v4().to_string()),
            claude(uuid::Uuid::new_v4().to_string())
        )
    })
    .await;
    for refused in [first, second] {
        let refused = refused.unwrap_err().to_string();
        assert!(
            halterio_proto::cloud_chats::needs_claude_plan(&refused),
            "{refused}"
        );
    }
    let added: Vec<String> = posts(&state)
        .into_iter()
        .filter(|path| path.ends_with("/computers"))
        .collect();
    assert_eq!(added.len(), 1, "one computer: {added:?}");

    // The computer comes up and pairs; a chat that needs no plan waits for
    // it and lands there, without setting up another.
    let status = host
        .local
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
        )
        .await
        .unwrap();
    assert_eq!(status["listening"], true, "{status}");
    let offer = host
        .local
        .call(methods::BEGIN_PAIRING, json!({}))
        .await
        .unwrap();
    state.lock().unwrap().pairing = Some((
        offer["uri"].as_str().unwrap().to_string(),
        host.core.device_id.clone(),
    ));
    approve_pairings(&host);
    let placed = within("a chat on the new computer", async {
        laptop
            .local
            .call(
                methods::MUTATE,
                json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
                    "cloud": true }),
            )
            .await
    })
    .await
    .unwrap();
    assert_eq!(placed["deviceId"], host.core.device_id.as_str(), "{placed}");
    let posts_now = posts(&state);
    assert_eq!(
        posts_now
            .iter()
            .filter(|path| path.ends_with("/computers"))
            .count(),
        1,
        "{posts_now:?}"
    );

    // With the plan saved, Claude Code isn't stopped up front any more: what
    // the computer itself can run decides (this one has only the mock).
    state.lock().unwrap().vault_claude = Some(true);
    let refused = claude(uuid::Uuid::new_v4().to_string())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        !refused.contains(halterio_proto::cloud_chats::CLAUDE_PLAN_NEEDED),
        "{refused}"
    );
    assert!(
        refused.contains("isn't signed in on Cloud computer"),
        "{refused}"
    );
}

/// The composer still names a computer deleted elsewhere (the web app), and
/// the account has none left: nothing is made until the person agrees to a
/// new one, and then the chat goes there, instead of refusing the stale name.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_naming_a_deleted_computer_asks_then_goes_to_the_one_it_sets_up() {
    let state = Arc::new(Mutex::new(EdgeState {
        polls_to_ready: 1,
        ..EdgeState::default()
    }));
    let laptop = engine(Some(stateful_edge(state.clone()).await)).await;
    let host = engine(None).await;
    let status = host
        .local
        .call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
        )
        .await
        .unwrap();
    assert_eq!(status["listening"], true, "{status}");
    let offer = host
        .local
        .call(methods::BEGIN_PAIRING, json!({}))
        .await
        .unwrap();
    state.lock().unwrap().pairing = Some((
        offer["uri"].as_str().unwrap().to_string(),
        host.core.device_id.clone(),
    ));
    approve_pairings(&host);

    let send = |agreed: bool| {
        let mut create = json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(),
            "cloud": true, "cloudComputerId": "cc-gone" });
        if agreed {
            create["firstComputer"] = json!({});
        }
        laptop.local.call(methods::MUTATE, create)
    };
    let refused = send(false).await.unwrap_err().to_string();
    assert!(
        halterio_proto::cloud_chats::needs_first_computer(&refused),
        "{refused}"
    );
    assert!(state.lock().unwrap().computers.is_empty(), "none was made");

    let placed = within("a chat naming a deleted computer", send(true))
        .await
        .unwrap();
    assert_eq!(placed["deviceId"], host.core.device_id.as_str(), "{placed}");
    let seen = state.lock().unwrap().seen.clone();
    let added = seen
        .iter()
        .filter(|(method, path)| method == "POST" && path.ends_with("/computers"))
        .count();
    assert_eq!(added, 1, "{seen:?}");
}
