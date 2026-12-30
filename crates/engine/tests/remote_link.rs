//! Direct Link end to end (RC1f, docs/design/remote-control.md §9): a real
//! host engine on a temp data dir with remote access on loopback, and a
//! controller dialing it with `halterio_remote::client`.
//!
//! Each scenario is its own test with its own engine, so the per-address
//! handshake limit (5 failures a minute from 127.0.0.1) never spans tests.
//! Most scenarios dial with the bare client a phone uses; the last ones put a
//! second engine in front as the controller (RC3, `remote_peers`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, SessionCommandPayload, SessionMessageEntry,
    TranscriptFrame, apply_transcript_frame,
};
use halterio_engine::EngineCore;
use halterio_engine::registry::HarnessRegistry;
use halterio_harness::mock::MockHarness;
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, UserInputAnswer, UserInputQuestion,
};
use halterio_remote::policy::{Rule, Scope, rule};
use halterio_remote::{
    DirectLink, Identity, LinkEnd, Offer, PairRequest, PairedHost, PairingClient, PairingError,
    RemoteError, Scopes, client,
};
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// What the mock harness answers every ordinary prompt with.
const MOCK_TEXT: &str = "Mock harness reporting in.";
/// Bounds every wait; a passing run takes milliseconds.
const WAIT: Duration = Duration::from_secs(15);
/// How fast revoking must end a device's streams (design §5.3: revoke closes
/// the device's connections).
const REVOKE_WITHIN: Duration = Duration::from_secs(1);

// ---- the host ----

/// The mock harness, except that the prompt `/ask` asks one question and
/// finishes with the answer (the `respond_to_input` path).
struct MockWithQuestion(MockHarness);

#[async_trait]
impl Harness for MockWithQuestion {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Mock"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        self.0.models().await
    }
    async fn run_text(
        &self,
        request: RunRequest,
        controls: RunControls,
        instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.0.run_text(request, controls, instructions).await
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        if request.prompt.trim() != "/ask" {
            return self.0.run(request, controls).await;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let answers = (controls.request_input)(vec![UserInputQuestion {
                id: "q1".into(),
                header: "Pick".into(),
                question: "Which one?".into(),
                options: vec!["a".into(), "b".into()],
                option_details: Vec::new(),
                prefill: None,
                multiline: false,
                multi_select: false,
            }])
            .await
            .unwrap_or_default();
            let picked = answers
                .first()
                .and_then(|a| a.labels.first().cloned())
                .unwrap_or_else(|| "none".into());
            let _ = tx.send(Ok(AgentEvent::TextDelta {
                text: format!("picked {picked}"),
            }));
            let _ = tx.send(Ok(done()));
        });
        Ok(Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })))
    }
}

fn done() -> AgentEvent {
    AgentEvent::Done {
        status: DoneStatus::Completed,
        result: None,
        error: None,
        session_id: None,
    }
}

fn registry() -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(MockWithQuestion(MockHarness {
        script: vec![
            AgentEvent::TextDelta {
                text: MOCK_TEXT.into(),
            },
            done(),
        ],
    })));
    Arc::new(registry)
}

/// A host engine with remote access on `127.0.0.1`.
struct Host {
    dir: tempfile::TempDir,
    core: EngineCore,
    /// The in-process "local" client: IPC as the desktop app or CLI has it.
    local: RpcClient,
    /// `127.0.0.1:<port>`.
    addr: String,
}

impl Host {
    async fn start() -> Host {
        let dir = tempfile::tempdir().unwrap();
        let (core, local) = assemble(dir.path()).await;
        let status = local
            .call(
                methods::SET_REMOTE_ACCESS,
                json!({ "enabled": true, "bind": "127.0.0.1", "port": free_port() }),
            )
            .await
            .unwrap();
        assert_eq!(status["listening"], true, "{status}");
        let addr = status["addresses"][0].as_str().unwrap().to_string();
        Host {
            dir,
            core,
            local,
            addr,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        self.local
            .call(method, params)
            .await
            .unwrap_or_else(|err| panic!("{method}: {err}"))
    }

    /// Stop this engine and start another on the same data dir.
    async fn restart(self) -> Host {
        let Host {
            dir, core, addr, ..
        } = self;
        core.shutdown().await;
        drop(core);
        let (core, local) = assemble(dir.path()).await;
        Host {
            dir,
            core,
            local,
            addr,
        }
    }
}

async fn assemble(root: &std::path::Path) -> (EngineCore, RpcClient) {
    let core = EngineCore::assemble(&root.join("data"), registry(), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.start_remote_access().await;
    let local = halterio_rpc::memory_client(core.rpc_service());
    (core, local)
}

/// An ephemeral port. `SetRemoteAccess` refuses port 0 (it is persisted), so
/// ask the OS for one and hand it over.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

// ---- the controller ----

/// A device that paired with the host.
struct Device {
    identity: Identity,
    host: PairedHost,
    /// The id the host gave this device (`ListPairedDevices`, the audit).
    id: String,
}

impl Device {
    async fn resume(&self, addr: &str) -> halterio_remote::Result<DirectLink> {
        within(
            "resume",
            client::resume(addr, &self.identity, &self.host.host_key),
        )
        .await
    }
}

fn pair_request(name: &str, platform: &str) -> PairRequest {
    PairRequest {
        name: name.into(),
        platform: platform.into(),
        app_version: "0.3.0".into(),
        requested_scopes: None,
    }
}

async fn begin_pairing(host: &Host) -> Offer {
    let ticket = host.call(methods::BEGIN_PAIRING, json!({})).await;
    Offer::parse(ticket["uri"].as_str().unwrap()).unwrap()
}

/// The request the person at the host is asked about.
async fn pending_request(local: &RpcClient) -> Value {
    let mut requests = local
        .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut requests, "a pairing request", |view| {
        (!view["pending"].is_null()).then(|| view["pending"].clone())
    })
    .await
}

/// Pair a new device and approve it with `scopes`.
async fn pair(host: &Host, name: &str, platform: &str, scopes: Scopes) -> Device {
    let offer = begin_pairing(host).await;
    let identity = Identity::generate().unwrap();
    let request = pair_request(name, platform);
    let dialing = client::pair(&host.addr, &identity, PairingClient::Offer(offer), &request);
    let approving = async {
        let pending = pending_request(&host.local).await;
        assert_eq!(pending["name"], name);
        host.call(
            methods::APPROVE_PAIRING,
            json!({ "requestId": pending["requestId"], "scopes": scopes }),
        )
        .await
    };
    let (paired, approved) = within("pairing", async { tokio::join!(dialing, approving) }).await;
    let paired = paired.unwrap();
    assert_eq!(paired.device_id, host.core.device_id);
    assert_eq!(paired.scopes, scopes);
    Device {
        identity,
        host: paired,
        id: approved["device"]["id"].as_str().unwrap().to_string(),
    }
}

/// A pairing attempt that must fail, and fail without hanging.
async fn pair_fails(host: &Host, offer: Offer) -> RemoteError {
    let identity = Identity::generate().unwrap();
    let request = pair_request("Intruder", "android");
    let result = within(
        "a refused pairing",
        client::pair(&host.addr, &identity, PairingClient::Offer(offer), &request),
    )
    .await;
    let err = result.expect_err("pairing must fail");
    assert!(!matches!(err, RemoteError::Timeout), "{err}");
    err
}

fn assert_forbidden(result: Result<Value, halterio_rpc::RpcError>, why: &str, what: &str) {
    let err = result.expect_err(what).to_string();
    assert!(err.starts_with("forbidden:"), "{what}: {err}");
    assert!(err.contains(why), "{what}: {err}");
}

// ---- waiting ----

async fn within<F: std::future::Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(WAIT, future)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// A watch's current value: its first item.
async fn first_item(client: &RpcClient, method: &str) -> Value {
    let mut stream = client.subscribe(method, json!({})).await.unwrap();
    within(method, stream.recv())
        .await
        .unwrap_or_else(|| panic!("{method} ended"))
}

/// A stream's first item, for `params`.
async fn first_item_with(client: &RpcClient, method: &str, params: Value) -> Value {
    let mut stream = client.subscribe(method, params).await.unwrap();
    within(method, stream.recv())
        .await
        .unwrap_or_else(|| panic!("{method} ended"))
}

/// Read `stream` until `found` picks something out of an item.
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

fn session_status<'a>(sessions: &'a Value, chat_id: &str) -> Option<&'a str> {
    sessions
        .as_array()?
        .iter()
        .find(|s| s["chatId"] == chat_id)?
        .get("status")?
        .as_str()
}

/// A chat's transcript as a controller sees it through `WatchDocMessages`.
struct Transcript<'a> {
    client: &'a RpcClient,
    chat_id: String,
    stream: mpsc::Receiver<Value>,
    entries: Vec<SessionMessageEntry>,
}

impl<'a> Transcript<'a> {
    async fn open(client: &'a RpcClient, chat_id: &str) -> Transcript<'a> {
        Transcript {
            client,
            chat_id: chat_id.to_string(),
            stream: subscribe_doc(client, chat_id).await,
            entries: Vec::new(),
        }
    }

    async fn until<T>(
        &mut self,
        what: &str,
        mut found: impl FnMut(&[SessionMessageEntry]) -> Option<T>,
    ) -> T {
        within(what, async {
            loop {
                if let Some(found) = found(&self.entries) {
                    return found;
                }
                match self.stream.recv().await {
                    Some(item) => {
                        let frame: TranscriptFrame = serde_json::from_value(item).unwrap();
                        apply_transcript_frame(&mut self.entries, frame).unwrap();
                    }
                    // The engine may end a watch at a lifecycle boundary;
                    // clients resubscribe and get a fresh reset.
                    None => self.stream = subscribe_doc(self.client, &self.chat_id).await,
                }
            }
        })
        .await
    }
}

async fn subscribe_doc(client: &RpcClient, chat_id: &str) -> mpsc::Receiver<Value> {
    client
        .subscribe(methods::WATCH_DOC_MESSAGES, json!({ "chatId": chat_id }))
        .await
        .unwrap()
}

/// The text of the last complete assistant entry, if any.
fn last_reply(entries: &[SessionMessageEntry]) -> Option<String> {
    let entry = entries
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete))?;
    Some(
        entry
            .parts
            .iter()
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect(),
    )
}

/// The open question's request id, if the agent is waiting on one.
fn open_question(entries: &[SessionMessageEntry]) -> Option<String> {
    entries.iter().flat_map(|e| &e.parts).find_map(|p| match p {
        MessagePart::Input {
            request_id,
            resolved: false,
            ..
        } => Some(request_id.clone()),
        _ => None,
    })
}

/// The session's own new folder (`~`): another device's run can't pick a
/// folder outside a project, such as the engine's data folder (RC-1).
fn own_folder() -> &'static std::path::Path {
    std::path::Path::new("~")
}

fn run_command(prompt: &str, cwd: &std::path::Path) -> Value {
    serde_json::to_value(SessionCommandPayload::Run {
        request: RunRequest {
            account: None,
            mcp: None,
            prompt: prompt.into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: cwd.display().to_string(),
            sandbox: SandboxLevel::WorkspaceWrite,
            // Another device's run asks before it acts unless this computer
            // lets it (security audit 2026-12-05, RC-1).
            auto_approve: false,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
            env: Default::default(),
        },
        message_id: uuid::Uuid::new_v4().to_string(),
    })
    .unwrap()
}

async fn create_chat(link: &RpcClient, host: &Host) -> String {
    let chat_id = uuid::Uuid::new_v4().to_string();
    link.call(
        methods::MUTATE,
        json!({ "op": "createChat", "chatId": chat_id, "deviceId": host.core.device_id }),
    )
    .await
    .unwrap();
    chat_id
}

// ---- scenarios ----

/// Pairing needs the host's approval, and an offer works once: a rejected
/// request, a reused, cancelled or expired offer all fail cleanly.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_needs_approval_and_an_offer_works_once() {
    let host = Host::start().await;

    // Approved: the host shows the request, the device gets its credential.
    let offer = begin_pairing(&host).await;
    let identity = Identity::generate().unwrap();
    let request = pair_request("Test phone", "ios");
    let dialing = client::pair(
        &host.addr,
        &identity,
        PairingClient::Offer(offer.clone()),
        &request,
    );
    let approving = async {
        let pending = pending_request(&host.local).await;
        assert_eq!(pending["name"], "Test phone");
        assert_eq!(pending["platform"], "ios");
        assert_eq!(pending["confirmFingerprint"], false);
        assert_eq!(pending["suggestedScopes"], json!(Scopes::phone()));
        host.call(
            methods::APPROVE_PAIRING,
            json!({ "requestId": pending["requestId"], "scopes": pending["suggestedScopes"] }),
        )
        .await
    };
    let (paired, approved) = within("pairing", async { tokio::join!(dialing, approving) }).await;
    let paired = paired.unwrap();
    assert_eq!(paired.device_id, host.core.device_id);
    assert_eq!(paired.host_key, offer.host_key);
    assert_eq!(paired.scopes, Scopes::phone());
    assert_eq!(paired.addrs, std::slice::from_ref(&host.addr));
    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1);
    assert_eq!(devices["devices"][0]["id"], approved["device"]["id"]);
    assert_eq!(devices["devices"][0]["revoked"], false);

    // The approved offer is burned.
    pair_fails(&host, offer).await;

    // Rejected: the device learns it, nothing is stored, the offer is burned.
    let offer = begin_pairing(&host).await;
    let second = Identity::generate().unwrap();
    let request = pair_request("Second phone", "android");
    let dialing = client::pair(
        &host.addr,
        &second,
        PairingClient::Offer(offer.clone()),
        &request,
    );
    let rejecting = async {
        let pending = pending_request(&host.local).await;
        host.call(
            methods::REJECT_PAIRING,
            json!({ "requestId": pending["requestId"] }),
        )
        .await
    };
    let (rejected, _) = within("a rejection", async { tokio::join!(dialing, rejecting) }).await;
    let err = rejected.expect_err("a rejected device must not pair");
    assert!(err.to_string().contains("rejected"), "{err}");
    pair_fails(&host, offer).await;

    // Cancelled before anyone dialed.
    let offer = begin_pairing(&host).await;
    host.call(methods::CANCEL_PAIRING, json!({})).await;
    pair_fails(&host, offer).await;

    // Expired: the client refuses without dialing.
    let mut offer = begin_pairing(&host).await;
    offer.expires_at = 1;
    let err = client::pair(
        &host.addr,
        &identity,
        PairingClient::Offer(offer),
        &pair_request("Late phone", "ios"),
    )
    .await
    .expect_err("an expired offer must fail");
    assert!(
        matches!(err, RemoteError::Pairing(PairingError::Expired)),
        "{err}"
    );

    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1, "{devices}");
    let view = first_item(&host.local, methods::WATCH_PAIRING_REQUESTS).await;
    assert_eq!(view["pending"], Value::Null);
    host.core.shutdown().await;
}

/// The Phase 2 exit criterion: a paired phone observes the host, starts a
/// mock-harness run, and answers the agent's question.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_phone_drives_a_run_and_answers_a_question() {
    let host = Host::start().await;
    let phone = pair(&host, "Test phone", "ios", Scopes::phone()).await;
    let link = phone.resume(&host.addr).await.unwrap();
    let remote = link.client();

    // Observe.
    let device = remote.call(methods::LOCAL_DEVICE, json!({})).await.unwrap();
    assert_eq!(device["deviceId"], host.core.device_id);
    let harnesses = remote
        .call(methods::LIST_HARNESSES, json!({}))
        .await
        .unwrap();
    assert!(
        harnesses
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["id"] == "mock"),
        "{harnesses}"
    );
    let mut chats = remote
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let mut sessions = remote
        .subscribe(methods::WATCH_SESSIONS, json!({}))
        .await
        .unwrap();

    // Drive: create a chat and run the mock harness to completion.
    let chat_id = create_chat(remote, &host).await;
    wait_for(&mut chats, "the new chat", |chats| {
        chats
            .as_array()?
            .iter()
            .find(|c| c["id"] == chat_id.as_str())
            .map(|_| ())
    })
    .await;
    let mut transcript = Transcript::open(remote, &chat_id).await;
    remote
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "command": run_command("hello from the phone", own_folder()) }),
        )
        .await
        .unwrap();
    let reply = transcript.until("the mock reply", last_reply).await;
    assert!(reply.contains(MOCK_TEXT), "{reply}");
    wait_for(&mut sessions, "the run to settle", |s| {
        (session_status(s, &chat_id) == Some("idle")).then_some(())
    })
    .await;

    // The agent asks; the phone answers through QueueCommand respondInput.
    remote
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "command": run_command("/ask", own_folder()) }),
        )
        .await
        .unwrap();
    let request_id = transcript.until("the question", open_question).await;
    wait_for(&mut sessions, "awaiting input", |s| {
        (session_status(s, &chat_id) == Some("awaitingInput")).then_some(())
    })
    .await;
    let answer = SessionCommandPayload::RespondInput {
        request_id,
        answers: vec![UserInputAnswer {
            question_id: "q1".into(),
            labels: vec!["b".into()],
        }],
    };
    remote
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "command": answer }),
        )
        .await
        .unwrap();
    transcript
        .until("the answered turn", |entries| {
            (last_reply(entries).as_deref() == Some("picked b") && open_question(entries).is_none())
                .then_some(())
        })
        .await;
    wait_for(&mut sessions, "the answered run to settle", |s| {
        (session_status(s, &chat_id) == Some("idle")).then_some(())
    })
    .await;

    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"][0]["connections"], 1);
    drop(link);
    host.core.shutdown().await;
}

/// Scopes bound what a device can call: a missing scope, a local-only method
/// and a call naming another device are all denied before any handler runs.
#[tokio::test(flavor = "multi_thread")]
async fn scopes_bound_what_a_device_can_call() {
    let host = Host::start().await;
    let phone = pair(&host, "Test phone", "android", Scopes::phone()).await;
    let link = phone.resume(&host.addr).await.unwrap();
    let remote = link.client();

    // Without `workspace`.
    let read = json!({ "path": host.dir.path().display().to_string() });
    assert_forbidden(
        remote
            .call(methods::READ_WORKSPACE_FILE, read.clone())
            .await,
        "needs the workspace scope",
        "ReadWorkspaceFile",
    );

    // Calls may name the host as their target, never another device.
    let device = remote
        .call(
            methods::LOCAL_DEVICE,
            json!({ "targetDeviceId": host.core.device_id }),
        )
        .await
        .unwrap();
    assert_eq!(device["deviceId"], host.core.device_id);
    for method in [methods::LOCAL_DEVICE, methods::QUEUE_COMMAND] {
        assert_forbidden(
            remote
                .call(method, json!({ "targetDeviceId": "another-device" }))
                .await,
            "forward",
            method,
        );
    }

    // Rescoping applies to the live connection's next call. (Granting or
    // taking `cloud` closes the connection instead: see
    // `a_phone_with_cloud_reaches_the_hosts_cloud_computer`.)
    let every_but_cloud: Scopes = Scope::EVERY
        .into_iter()
        .filter(|s| *s != Scope::Cloud)
        .collect();
    host.call(
        methods::UPDATE_PAIRED_DEVICE,
        json!({ "deviceId": phone.id, "scopes": every_but_cloud }),
    )
    .await;
    let read = remote.call(methods::READ_WORKSPACE_FILE, read).await;
    if let Err(err) = read {
        assert!(!err.to_string().starts_with("forbidden:"), "{err}");
    }

    // Local-only methods stay denied whatever the scopes: remote access
    // management, the account, engine lifecycle, …
    let local_only: Vec<&str> = methods::ALL
        .iter()
        .copied()
        .filter(|m| rule(m) == Rule::LocalOnly)
        .collect();
    for method in [
        methods::BEGIN_PAIRING,
        methods::LIST_PAIRED_DEVICES,
        methods::REVOKE_PAIRED_DEVICE,
        methods::SET_REMOTE_ACCESS,
        methods::LIST_REMOTE_AUDIT,
        methods::SIGN_OUT,
        methods::STOP_ENGINE,
    ] {
        assert!(local_only.contains(&method), "{method} must be local only");
    }
    for method in local_only {
        assert_forbidden(
            remote.call(method, json!({})).await,
            "not available to paired devices",
            method,
        );
    }
    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1);
    drop(link);
    host.core.shutdown().await;
}

/// A stream call's refusal, or `Ok(Null)` once the host opened the stream.
async fn opened(
    client: &RpcClient,
    method: &str,
    params: Value,
) -> Result<Value, halterio_rpc::RpcError> {
    client
        .subscribe_checked(method, params)
        .await
        .map(|_| Value::Null)
}

/// Security review 2026-11-26, D-01: signed in, the host's registry also
/// holds the account's other computers' rows (two engines share one registry
/// room here, as the edge's does). A phone paired with the host, with the
/// default scopes, sees and reaches only the host's own rows: it can't list,
/// read or queue into a session on the laptop, and with `admin` it can't
/// delete, rename or remove the laptop's rows either. The account relay keeps
/// its account-wide view.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_phone_reaches_only_the_hosts_rows_on_a_signed_in_host() {
    let host = Host::start().await;
    let laptop_dir = tempfile::tempdir().unwrap();
    let (laptop, laptop_local) = assemble(laptop_dir.path()).await;
    let host_id = host.core.device_id.clone();
    let laptop_id = laptop.device_id.clone();
    let room = halterio_sync::registry::mock_server::MockRegistryServer::start().await;
    host.core.workspace.connect_registry_url(&room.url());
    laptop.workspace.connect_registry_url(&room.url());

    // A project and a session on the laptop, one session on the host.
    let space = uuid::Uuid::new_v4().to_string();
    let theirs = uuid::Uuid::new_v4().to_string();
    laptop_local
        .call(
            methods::MUTATE,
            json!({ "op": "createSpace", "spaceId": space, "deviceId": laptop_id,
                    "path": laptop_dir.path().display().to_string() }),
        )
        .await
        .unwrap();
    laptop_local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": theirs, "spaceId": space }),
        )
        .await
        .unwrap();
    laptop_local
        .call(
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": theirs, "title": "Laptop work" }),
        )
        .await
        .unwrap();
    let ours = create_chat(&host.local, &host).await;
    within("the laptop's rows on the host", async {
        loop {
            let workspace = &host.core.workspace;
            let devices = workspace.read_devices().unwrap_or_default();
            if workspace.chat(&theirs).unwrap().is_some()
                && workspace.space(&space).unwrap().is_some()
                && devices.iter().any(|d| d.id == laptop_id)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    let phone = pair(&host, "Phone", "ios", Scopes::phone()).await;
    let link = phone.resume(&host.addr).await.unwrap();
    let remote = link.client();

    // Lists: the host's rows only.
    let chats = first_item(remote, methods::WATCH_CHATS).await;
    assert!(find(&chats, &ours).is_some(), "{chats}");
    assert!(find(&chats, &theirs).is_none(), "{chats}");
    let devices = first_item(remote, methods::WATCH_DEVICES).await;
    assert!(find(&devices, &host_id).is_some(), "{devices}");
    assert!(find(&devices, &laptop_id).is_none(), "{devices}");
    let spaces = first_item(remote, methods::WATCH_SPACES).await;
    assert!(find(&spaces, &space).is_none(), "{spaces}");
    let sessions = first_item(remote, methods::WATCH_SESSIONS).await;
    assert!(
        sessions
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["deviceId"] != laptop_id.as_str()),
        "{sessions}"
    );

    // Reading or driving the laptop's session by its id is refused.
    for method in [
        methods::WATCH_DOC_MESSAGES,
        methods::WATCH_QUEUE,
        methods::WATCH_CHECKOUT_DIFF_STATS,
    ] {
        assert_forbidden(
            opened(remote, method, json!({ "chatId": theirs })).await,
            "forward",
            method,
        );
    }
    for (method, params) in [
        (
            methods::QUEUE_COMMAND,
            json!({ "chatId": theirs, "command": run_command("hi", own_folder()) }),
        ),
        (
            methods::QUEUE_MESSAGE,
            json!({ "chatId": theirs, "text": "later" }),
        ),
        (
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": theirs, "title": "Mine now" }),
        ),
        (
            methods::MUTATE,
            json!({ "op": "markChatSeen", "chatId": theirs }),
        ),
        (
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "spaceId": space }),
        ),
        (
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "parentChatId": theirs }),
        ),
    ] {
        assert_forbidden(
            remote.call(method, params.clone()).await,
            "forward",
            &format!("{method} {params}"),
        );
    }
    // Its own session still works.
    remote
        .call(
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": ours, "title": "Phone's" }),
        )
        .await
        .unwrap();

    // With admin and workspace: no deleting, renaming or removing the
    // laptop's rows, and no project made in its name.
    let every_but_cloud: Scopes = Scope::EVERY
        .into_iter()
        .filter(|s| *s != Scope::Cloud)
        .collect();
    let tablet = pair(&host, "Tablet", "ios", every_but_cloud).await;
    let tablet_link = tablet.resume(&host.addr).await.unwrap();
    for params in [
        json!({ "op": "deleteChat", "chatId": theirs }),
        json!({ "op": "trashChat", "chatId": theirs }),
        json!({ "op": "deleteSpace", "spaceId": space }),
        json!({ "op": "renameSpace", "spaceId": space, "name": "Mine" }),
        json!({ "op": "renameDevice", "deviceId": laptop_id, "name": "Mine" }),
        json!({ "op": "removeDevice", "deviceId": laptop_id }),
        json!({ "op": "createSpace", "spaceId": uuid::Uuid::new_v4().to_string(),
                "deviceId": laptop_id, "path": "/" }),
    ] {
        assert_forbidden(
            tablet_link
                .client()
                .call(methods::MUTATE, params.clone())
                .await,
            "forward",
            &params.to_string(),
        );
    }
    // The laptop itself, as the account introduces it (its paired id is its
    // engine's), may name its own session: Mesh delegating to the host makes
    // a session there under the laptop's.
    let laptop_identity = Identity::load_or_create(laptop.remote.data_dir()).unwrap();
    let host_key = *Identity::load_or_create(host.core.remote.data_dir())
        .unwrap()
        .public_key();
    host.core
        .remote
        .set_account_devices(vec![halterio_remote::AccountEntry {
            id: laptop_id.clone(),
            kind: halterio_remote::AccountKind::Computer,
            name: "Laptop".into(),
            platform: "macos".into(),
            public_key: *laptop_identity.public_key(),
            revoked: false,
            admission: 1,
        }])
        .await
        .unwrap();
    let laptop_link = within(
        "the laptop's resume",
        client::resume(&host.addr, &laptop_identity, &host_key),
    )
    .await
    .unwrap();
    let delegate = uuid::Uuid::new_v4().to_string();
    laptop_link
        .client()
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": delegate, "deviceId": host_id,
                    "parentChatId": theirs }),
        )
        .await
        .unwrap();
    assert!(host.core.workspace.chat(&delegate).unwrap().is_some());
    drop(laptop_link);

    let laptop_chat = laptop.workspace.chat(&theirs).unwrap().unwrap();
    assert_eq!(laptop_chat.title.as_deref(), Some("Laptop work"));
    assert!(laptop.workspace.space(&space).unwrap().is_some());

    // The account relay (a signed-in phone or the web app) keeps the
    // account-wide view; that is the account model until P2.
    let relay = halterio_rpc::memory_client(host.core.relay_service());
    let chats = first_item(&relay, methods::WATCH_CHATS).await;
    assert!(find(&chats, &theirs).is_some(), "{chats}");

    drop(tablet_link);
    drop(link);
    laptop.shutdown().await;
    host.core.shutdown().await;
}

/// Revoking a device ends its live streams within a second, and it can't
/// resume afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn revoking_ends_live_streams_and_refuses_resume() {
    let host = Host::start().await;
    let phone = pair(&host, "Lost phone", "ios", Scopes::phone()).await;
    let mut link = phone.resume(&host.addr).await.unwrap();
    let chat_id = create_chat(link.client(), &host).await;
    let mut sessions = link
        .client()
        .subscribe(methods::WATCH_SESSIONS, json!({}))
        .await
        .unwrap();
    let mut doc = subscribe_doc(link.client(), &chat_id).await;
    within("the first sessions item", sessions.recv())
        .await
        .unwrap();
    within("the first transcript frame", doc.recv())
        .await
        .unwrap();

    host.call(
        methods::REVOKE_PAIRED_DEVICE,
        json!({ "deviceId": phone.id }),
    )
    .await;
    let ended = tokio::time::timeout(REVOKE_WITHIN, async {
        while sessions.recv().await.is_some() {}
        while doc.recv().await.is_some() {}
        link.ended().await
    })
    .await
    .expect("revoking must end the device's streams within a second");
    assert!(matches!(ended, LinkEnd::Revoked), "{ended:?}");

    let err = phone
        .resume(&host.addr)
        .await
        .err()
        .expect("a revoked device must not resume");
    assert!(!matches!(err, RemoteError::Timeout), "{err}");
    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"][0]["revoked"], true);
    assert_eq!(devices["devices"][0]["connections"], 0);
    let presence = first_item(&host.local, methods::WATCH_REMOTE_PRESENCE).await;
    assert_eq!(presence, json!({ "devices": [] }));
    host.core.shutdown().await;
}

/// A paired device resumes, without pairing again, after remote access is
/// turned off and on and after the engine restarts.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_device_reconnects_after_the_listener_restarts() {
    let host = Host::start().await;
    let laptop = pair(&host, "Laptop", "macos", Scopes::computer()).await;
    let mut link = laptop.resume(&host.addr).await.unwrap();
    link.client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();

    // Off: the connection closes without revoking, and nothing listens.
    let status = host
        .call(methods::SET_REMOTE_ACCESS, json!({ "enabled": false }))
        .await;
    assert_eq!(status["listening"], false);
    let ended = within("the link to close", link.ended()).await;
    assert!(!matches!(ended, LinkEnd::Revoked), "{ended:?}");
    assert!(laptop.resume(&host.addr).await.is_err());

    // On again, on the same port.
    let status = host
        .call(methods::SET_REMOTE_ACCESS, json!({ "enabled": true }))
        .await;
    assert_eq!(status["listening"], true, "{status}");
    assert_eq!(status["addresses"], json!([host.addr]));
    let link = laptop.resume(&host.addr).await.unwrap();
    let device = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(device["deviceId"], host.core.device_id);
    drop(link);

    // A new engine on the same data dir listens by itself and knows the device.
    let device_id = host.core.device_id.clone();
    let host = host.restart().await;
    assert_eq!(host.core.device_id, device_id);
    let status = host.call(methods::REMOTE_STATUS, json!({})).await;
    assert_eq!(status["listening"], true, "{status}");
    assert_eq!(status["addresses"], json!([host.addr]));
    let link = laptop.resume(&host.addr).await.unwrap();
    let device = link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();
    assert_eq!(device["deviceId"], device_id);
    let devices = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    assert_eq!(devices["devices"].as_array().unwrap().len(), 1);
    assert_eq!(devices["devices"][0]["id"], laptop.id);
    // The audit survived the restart too.
    let audit = host
        .call(methods::LIST_REMOTE_AUDIT, json!({ "deviceId": laptop.id }))
        .await;
    let calls = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get("event").is_none())
        .count();
    assert_eq!(calls, 3, "{audit}");
    drop(link);
    host.core.shutdown().await;
}

/// Every call a device makes lands in the audit log with its outcome,
/// newest first, and the log filters by device.
#[tokio::test(flavor = "multi_thread")]
async fn the_audit_log_records_every_call() {
    let host = Host::start().await;
    let phone = pair(&host, "Test phone", "ios", Scopes::phone()).await;
    let laptop = pair(&host, "Laptop", "macos", Scopes::computer()).await;
    let phone_link = phone.resume(&host.addr).await.unwrap();
    let remote = phone_link.client();

    let mut chats = remote
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    within("the chat list", chats.recv()).await.unwrap();
    let chat_id = create_chat(remote, &host).await;
    let denied = [
        (
            methods::READ_WORKSPACE_FILE,
            json!({ "path": "/etc/hosts" }),
        ),
        (methods::BEGIN_PAIRING, json!({})),
        (
            methods::LOCAL_DEVICE,
            json!({ "targetDeviceId": "another-device" }),
        ),
    ];
    for (method, params) in &denied {
        remote.call(method, params.clone()).await.unwrap_err();
    }
    remote
        .call(methods::MUTATE, json!({ "op": "noSuchOp" }))
        .await
        .unwrap_err();

    let laptop_link = laptop.resume(&host.addr).await.unwrap();
    laptop_link
        .client()
        .call(methods::LOCAL_DEVICE, json!({}))
        .await
        .unwrap();

    let summary = |entries: &Value| -> Vec<(String, String, String, Value)> {
        entries["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e.get("event").is_none())
            .map(|e| {
                (
                    e["deviceId"].as_str().unwrap().to_string(),
                    e["method"].as_str().unwrap().to_string(),
                    e["outcome"].as_str().unwrap().to_string(),
                    e["chatId"].clone(),
                )
            })
            .collect()
    };
    let entry = |device: &Device, method: &str, outcome: &str, chat: Value| {
        (
            device.id.clone(),
            method.to_string(),
            outcome.to_string(),
            chat,
        )
    };
    let phone_calls = vec![
        // The policy refuses an op it doesn't know before the engine parses it.
        entry(&phone, methods::MUTATE, "denied", Value::Null),
        entry(&phone, methods::LOCAL_DEVICE, "denied", Value::Null),
        entry(&phone, methods::BEGIN_PAIRING, "denied", Value::Null),
        entry(&phone, methods::READ_WORKSPACE_FILE, "denied", Value::Null),
        entry(&phone, methods::MUTATE, "ok", json!(chat_id)),
        entry(&phone, methods::WATCH_CHATS, "ok", Value::Null),
    ];

    let all = host.call(methods::LIST_REMOTE_AUDIT, json!({})).await;
    let mut expected = vec![entry(&laptop, methods::LOCAL_DEVICE, "ok", Value::Null)];
    expected.extend(phone_calls.iter().cloned());
    assert_eq!(summary(&all), expected);
    let phone_only = host
        .call(methods::LIST_REMOTE_AUDIT, json!({ "deviceId": phone.id }))
        .await;
    assert_eq!(summary(&phone_only), phone_calls);
    // Next to the calls: when it paired and connected, and from where
    // (security review R-13).
    let events: Vec<(String, Value)> = phone_only["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| Some((e.get("event")?.as_str()?.to_string(), e["address"].clone())))
        .collect();
    assert_eq!(
        events,
        [
            ("connected".to_string(), json!("127.0.0.1")),
            ("paired".to_string(), Value::Null),
        ]
    );
    host.core.shutdown().await;
}

// ---- a second engine as the controller (RC3) ----

/// A controller engine with no remote access of its own: it only dials.
struct Controller {
    _dir: tempfile::TempDir,
    core: EngineCore,
    local: RpcClient,
}

impl Controller {
    async fn start() -> Controller {
        let dir = tempfile::tempdir().unwrap();
        let (core, local) = assemble(dir.path()).await;
        Controller {
            _dir: dir,
            core,
            local,
        }
    }

    /// Pair through `AddRemoteHost` with `params`, approving on `host` with
    /// what it suggests. Returns the stream's events.
    async fn add_host(&self, host: &Host, params: Value) -> Vec<Value> {
        add_host(&self.local, host, params).await
    }
}

/// `controller` pairs with `host` through `AddRemoteHost` with `params`,
/// approved on `host` with what it suggests. Returns the stream's events.
async fn add_host(controller: &RpcClient, host: &Host, params: Value) -> Vec<Value> {
    let events = controller
        .subscribe(methods::ADD_REMOTE_HOST, params)
        .await
        .unwrap();
    paired_events(events, host).await
}

/// [`add_host`] through the engine's Cloud pairing path, as
/// `CloudComputerConnect` pairs once the edge opened the offer: the host is
/// saved as a Cloud computer (D-03).
async fn add_cloud_host(controller: &EngineCore, host: &Host, params: Value) -> Vec<Value> {
    let halterio_rpc::RpcReply::Stream(mut stream) =
        controller.peers.add_cloud_host(params).unwrap()
    else {
        panic!("pairing streams its progress");
    };
    let (tx, events) = mpsc::channel(8);
    tokio::spawn(async move {
        while let Some(event) = stream.next().await {
            if tx.send(event).await.is_err() {
                break;
            }
        }
    });
    paired_events(events, host).await
}

/// Approve the pairing request on `host` while collecting `events` up to
/// the outcome.
async fn paired_events(mut events: mpsc::Receiver<Value>, host: &Host) -> Vec<Value> {
    let approving = async {
        let pending = pending_request(&host.local).await;
        assert_eq!(pending["platform"], std::env::consts::OS);
        host.call(
            methods::APPROVE_PAIRING,
            json!({
                "requestId": pending["requestId"],
                "scopes": pending["suggestedScopes"],
                "fingerprintConfirmed": pending["confirmFingerprint"],
            }),
        )
        .await
    };
    let collecting = async {
        let mut seen = Vec::new();
        while let Some(event) = events.recv().await {
            let last = event["event"] != "waiting";
            seen.push(event);
            if last {
                break;
            }
        }
        seen
    };
    let (events, _) = within("pairing a computer", async {
        tokio::join!(collecting, approving)
    })
    .await;
    events
}

fn find<'a>(rows: &'a Value, id: &str) -> Option<&'a Value> {
    rows.as_array()?.iter().find(|row| row["id"] == id)
}

/// A second engine pairs with the host, sees it as a device, and drives a
/// run there: `Mutate` and `targetDeviceId` calls go over the Direct Link.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_shows_the_host_and_drives_it() {
    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;

    let events = controller
        .add_host(&host, json!({ "link": offer["uri"] }))
        .await;
    let paired = events.last().unwrap();
    assert_eq!(paired["event"], "paired", "{events:?}");
    assert_eq!(paired["host"]["id"], host_id.as_str());
    assert_eq!(paired["host"]["scopes"], json!(Scopes::computer()));
    let status = host.call(methods::REMOTE_STATUS, json!({})).await;
    assert_eq!(events[0]["fingerprint"], status["fingerprint"]);

    // The host shows up as a device, connected.
    let mut devices = controller
        .local
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    let device = wait_for(&mut devices, "the host's device row", |devices| {
        find(devices, &host_id).cloned()
    })
    .await;
    assert!(
        device["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("direct-link-host")),
        "{device}"
    );
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;

    // Create a session on the host from the controller; it appears in the
    // controller's own chat list.
    let mut chats = controller
        .local
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let chat_id = uuid::Uuid::new_v4().to_string();
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "deviceId": host_id }),
        )
        .await
        .unwrap();
    wait_for(&mut chats, "the session on the host", |chats| {
        find(chats, &chat_id)
            .filter(|chat| chat["deviceId"] == host_id.as_str())
            .map(|_| ())
    })
    .await;
    assert!(
        host.core.workspace.chat(&chat_id).unwrap().is_some(),
        "the chat lives on the host"
    );

    // Drive a run there and read the reply through the controller. The
    // desktop watches a transcript by chat id alone, as it does for account
    // devices; the engine knows the chat is the host's.
    let mut doc = controller
        .local
        .subscribe(methods::WATCH_DOC_MESSAGES, json!({ "chatId": chat_id }))
        .await
        .unwrap();
    controller
        .local
        .call(
            methods::QUEUE_COMMAND,
            json!({
                "chatId": chat_id,
                "targetDeviceId": host_id,
                "command": run_command("hello from the other computer", own_folder()),
            }),
        )
        .await
        .unwrap();
    let mut entries = Vec::new();
    within("the mock reply over the link", async {
        loop {
            if last_reply(&entries).is_some_and(|reply| reply.contains(MOCK_TEXT)) {
                break;
            }
            let item = doc.recv().await.expect("the transcript stream ended");
            let frame: TranscriptFrame = serde_json::from_value(item).unwrap();
            apply_transcript_frame(&mut entries, frame).unwrap();
        }
    })
    .await;

    // Session-addressed Mutate ops run on the host too.
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": chat_id, "title": "Over the link" }),
        )
        .await
        .unwrap();
    wait_for(&mut chats, "the renamed session", |chats| {
        (find(chats, &chat_id)?["title"] == "Over the link").then_some(())
    })
    .await;
    assert_eq!(
        host.core
            .workspace
            .chat(&chat_id)
            .unwrap()
            .unwrap()
            .title
            .as_deref(),
        Some("Over the link")
    );

    // A new title is written on the host, where the session's doc lives.
    let regenerated = within("a new title over the link", async {
        loop {
            match controller
                .local
                .call(methods::REGENERATE_CHAT_TITLE, json!({ "chatId": chat_id }))
                .await
            {
                Ok(reply) => break reply,
                // The first turn's automatic title may still hold the session.
                Err(err) if err.to_string().contains("already") => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(err) => panic!("{err}"),
            }
        }
    })
    .await;
    assert_eq!(regenerated["previous"], "Over the link");
    assert_eq!(
        host.core.workspace.chat(&chat_id).unwrap().unwrap().title,
        regenerated["title"].as_str().map(str::to_string)
    );

    // Revoked on the host: the controller learns it and stops dialing.
    let paired = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    let device_id = paired["devices"][0]["id"].clone();
    host.call(
        methods::REVOKE_PAIRED_DEVICE,
        json!({ "deviceId": device_id }),
    )
    .await;
    wait_for(&mut hosts, "the revoke", |view| {
        (view["hosts"][0]["state"] == "revoked").then_some(())
    })
    .await;
    let err = controller
        .local
        .call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": host_id }),
        )
        .await
        .expect_err("a revoked host can't be called");
    assert!(err.to_string().contains("no longer accepts"), "{err}");

    // Removing it drops its rows.
    controller
        .local
        .call(methods::REMOVE_REMOTE_HOST, json!({ "hostId": host_id }))
        .await
        .unwrap();
    wait_for(&mut chats, "the host's sessions to go", |chats| {
        find(chats, &chat_id).is_none().then_some(())
    })
    .await;
    controller.core.shutdown().await;
    host.core.shutdown().await;
}

/// Security review 2026-11-26 (A-01, A-07, A-09): a paired computer, and a
/// relay peer of it whose calls it forwards, are other devices on the host:
/// no absolute read reaches the host's data folder, whoever asks on the
/// controller, while the host's own app still reads it. And a relay peer
/// can't rename or remove the controller's paired host.
#[tokio::test(flavor = "multi_thread")]
async fn a_forwarded_call_stays_another_device_s_on_the_host() {
    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = controller
        .add_host(&host, json!({ "link": offer["uri"] }))
        .await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;
    let chat_id = uuid::Uuid::new_v4().to_string();
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "deviceId": host_id }),
        )
        .await
        .unwrap();
    let chat = host.core.workspace.chat(&chat_id).unwrap().unwrap();
    assert!(
        chat.cwd.as_deref().is_some_and(|cwd| cwd.contains("scratch")),
        "{chat:?}"
    );

    let secret = host.dir.path().join("data").join("secret.json");
    std::fs::write(&secret, "{}").unwrap();
    let read = json!({
        "chatId": chat_id,
        "path": secret.to_string_lossy(),
        "targetDeviceId": host_id,
    });
    // The host's own app reads any absolute path, as before.
    let mine = host
        .local
        .call(methods::READ_WORKSPACE_FILE, read.clone())
        .await
        .expect("the host's app reads it");
    assert_eq!(mine["text"], "{}");
    // The controller's app, over Direct Link, is another device there.
    let err = controller
        .local
        .call(methods::READ_WORKSPACE_FILE, read.clone())
        .await
        .expect_err("the host's data folder over Direct Link");
    assert!(err.to_string().contains("own computer"), "{err}");
    // And a relay peer of the controller, forwarded on, stays one.
    let relay = halterio_rpc::memory_client(controller.core.relay_service());
    let err = relay
        .call(methods::READ_WORKSPACE_FILE, read)
        .await
        .expect_err("the host's data folder through the controller's relay");
    assert!(err.to_string().contains("own computer"), "{err}");

    // A-07: the controller's paired hosts are managed on the controller.
    for op in [
        json!({ "op": "renameDevice", "deviceId": host_id, "name": "Mine now" }),
        json!({ "op": "removeDevice", "deviceId": host_id }),
    ] {
        let err = relay
            .call(methods::MUTATE, op.clone())
            .await
            .expect_err("a relay peer manages the controller's paired host");
        assert!(err.to_string().contains("Remote access"), "{op}: {err}");
    }
    let view = controller
        .local
        .call(methods::LIST_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    assert_eq!(view["hosts"][0]["id"], host_id.as_str(), "{view}");
    controller.core.shutdown().await;
    host.core.shutdown().await;
}

/// A WSL distro through its Windows host (docs/design/wsl.md §2.9): the
/// "Windows" engine pairs with the "distro" engine and relays it; a computer
/// paired with Windows sees the distro as a device of its own and drives a
/// run there, within the scopes Windows granted it.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_reaches_the_hosts_wsl_distro() {
    let distro = Host::start().await;
    let windows = Host::start().await;
    let controller = Controller::start().await;
    let distro_id = distro.core.device_id.clone();
    let windows_id = windows.core.device_id.clone();

    // Windows pairs with its distro, as `wsl::pairing` does, and relays it.
    let offer = distro.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = add_host(&windows.local, &distro, json!({ "link": offer["uri"] })).await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    windows.core.peers.set_relayed(&distro_id, true);

    let offer = windows.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = controller
        .add_host(&windows, json!({ "link": offer["uri"] }))
        .await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");

    // The distro is a device on the controller, marked as relayed and named
    // after the computer it's on.
    let mut devices = controller
        .local
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    let device = wait_for(&mut devices, "the distro's device row", |devices| {
        find(devices, &windows_id)?;
        find(devices, &distro_id).cloned()
    })
    .await;
    let capabilities = device["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("relayed-device")), "{device}");
    assert!(
        capabilities.contains(&json!("direct-link-host")),
        "{device}"
    );
    assert!(
        device["name"].as_str().unwrap().contains(" on "),
        "{device}"
    );

    // A session made on the distro from the controller lives there.
    let mut chats = controller
        .local
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let chat_id = uuid::Uuid::new_v4().to_string();
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "deviceId": distro_id }),
        )
        .await
        .unwrap();
    wait_for(&mut chats, "the session on the distro", |chats| {
        find(chats, &chat_id)
            .filter(|chat| chat["deviceId"] == distro_id.as_str())
            .map(|_| ())
    })
    .await;
    assert!(distro.core.workspace.chat(&chat_id).unwrap().is_some());
    assert!(windows.core.workspace.chat(&chat_id).unwrap().is_none());

    // Drive a run by chat id alone, as the desktop does, and read the reply.
    let mut doc = controller
        .local
        .subscribe(methods::WATCH_DOC_MESSAGES, json!({ "chatId": chat_id }))
        .await
        .unwrap();
    controller
        .local
        .call(
            methods::QUEUE_COMMAND,
            json!({
                "chatId": chat_id,
                "command": run_command("hello from two hops away", own_folder()),
            }),
        )
        .await
        .unwrap();
    let mut entries = Vec::new();
    within("the mock reply through Windows", async {
        loop {
            if last_reply(&entries).is_some_and(|reply| reply.contains(MOCK_TEXT)) {
                break;
            }
            let item = doc.recv().await.expect("the transcript stream ended");
            let frame: TranscriptFrame = serde_json::from_value(item).unwrap();
            apply_transcript_frame(&mut entries, frame).unwrap();
        }
    })
    .await;

    // Session-addressed Mutate ops reach the distro too.
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": chat_id, "title": "Two hops" }),
        )
        .await
        .unwrap();
    wait_for(&mut chats, "the renamed session", |chats| {
        (find(chats, &chat_id)?["title"] == "Two hops").then_some(())
    })
    .await;

    // Windows' grant bounds the distro: no terminal scope, no terminal there.
    assert_forbidden(
        controller
            .local
            .call(
                methods::OPEN_TERMINAL,
                json!({ "targetDeviceId": distro_id, "cwd": "/" }),
            )
            .await,
        "terminal",
        "a terminal on the distro without the scope",
    );
    // The distro is Windows' to rename or remove.
    let err = controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "removeDevice", "deviceId": distro_id }),
        )
        .await
        .expect_err("a relayed device isn't the controller's to remove");
    assert!(err.to_string().contains("belongs to"), "{err}");

    // Windows stops relaying: the distro leaves the controller's devices and
    // can't be called through Windows any more.
    windows.core.peers.set_relayed(&distro_id, false);
    wait_for(&mut devices, "the distro to go", |devices| {
        find(devices, &distro_id).is_none().then_some(())
    })
    .await;
    let err = controller
        .local
        .call(
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": distro_id }),
        )
        .await
        .expect_err("a device Windows doesn't relay can't be reached");
    assert!(!err.to_string().is_empty());

    controller.core.shutdown().await;
    windows.core.shutdown().await;
    distro.core.shutdown().await;
}

/// Cloud on a phone (docs/design/remote-control.md §5.3a): the "desktop"
/// engine pairs with a "Cloud computer" engine through its Cloud pairing path
/// (what `CloudComputerConnect` does once the edge opened the offer), so it
/// knows it as one of the account's Cloud computers. A phone with `cloud` sees it and drives a session
/// there by chat id alone, bounded by its other scopes; a phone without `cloud`
/// can't see or reach it, by any path. Taking `cloud` away, or granting it,
/// closes the phone's link, so its streams resume into the view it now has.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_with_cloud_reaches_the_hosts_cloud_computer() {
    let cloud = Host::start().await;
    let desktop = Host::start().await;
    let cloud_id = cloud.core.device_id.clone();
    let desktop_id = desktop.core.device_id.clone();
    let offer = cloud.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = add_cloud_host(&desktop.core, &cloud, json!({ "link": offer["uri"] })).await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    let mut hosts = desktop
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "the link to the Cloud computer", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;
    assert_eq!(
        desktop.core.peers.relay_kind(&cloud_id),
        Some(halterio_remote::Relayed::CloudComputer)
    );

    // A session the person started on the Cloud computer from the desktop.
    let existing = uuid::Uuid::new_v4().to_string();
    desktop
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": existing, "deviceId": cloud_id }),
        )
        .await;
    within("the session on the Cloud computer", async {
        while cloud.core.workspace.chat(&existing).unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;

    let plain = pair(&desktop, "Old phone", "ios", Scopes::phone()).await;
    let phone = pair(&desktop, "Phone", "ios", Scopes::phone().with(Scope::Cloud)).await;
    let plain_link = plain.resume(&desktop.addr).await.unwrap();
    let link = phone.resume(&desktop.addr).await.unwrap();
    let (old, remote) = (plain_link.client(), link.client());

    // With cloud: the Cloud computer is a device, marked as one, and its
    // sessions are listed.
    let mut devices = remote
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    let device = wait_for(&mut devices, "the Cloud computer's row", |devices| {
        find(devices, &desktop_id)?;
        find(devices, &cloud_id).cloned()
    })
    .await;
    let capabilities = device["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("relayed-device")), "{device}");
    assert!(capabilities.contains(&json!("cloud-computer")), "{device}");
    let mut chats = remote
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    wait_for(&mut chats, "the Cloud session on the phone", |chats| {
        find(chats, &existing).map(|_| ())
    })
    .await;

    // Without: nothing of it shows, and no path reaches it.
    let old_devices = first_item(old, methods::WATCH_DEVICES).await;
    assert!(find(&old_devices, &cloud_id).is_none(), "{old_devices}");
    let old_chats = first_item(old, methods::WATCH_CHATS).await;
    assert!(find(&old_chats, &existing).is_none(), "{old_chats}");
    for (method, params) in [
        (
            methods::LIST_HARNESSES,
            json!({ "targetDeviceId": cloud_id }),
        ),
        (
            methods::QUEUE_COMMAND,
            json!({ "chatId": existing, "targetDeviceId": cloud_id, "command": run_command("hi", own_folder()) }),
        ),
        (
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "deviceId": cloud_id }),
        ),
    ] {
        assert_forbidden(
            old.call(method, params).await,
            "forward",
            "a Cloud computer without cloud",
        );
    }
    for method in [
        methods::CLOUD_COMPUTERS,
        methods::CLOUD_COMPUTER_START,
        methods::CLOUD_COMPUTER_STOP,
        methods::RESOLVE_CLOUD_COMPUTER,
    ] {
        assert_forbidden(
            old.call(method, json!({ "id": "cc-1" })).await,
            "needs the cloud scope",
            method,
        );
    }
    assert_forbidden(
        old.call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "cloud": true }),
        )
        .await,
        "needs the cloud scope",
        "a Cloud session without cloud",
    );
    // With cloud the phone drives a run there by chat id, as it does on the
    // desktop, and reads the reply.
    let mut transcript = Transcript::open(remote, &existing).await;
    remote
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": existing, "command": run_command("hello from the phone", own_folder()) }),
        )
        .await
        .unwrap();
    let reply = transcript
        .until("the Cloud computer's reply", last_reply)
        .await;
    assert!(reply.contains(MOCK_TEXT), "{reply}");
    // It ran there, not on the desktop.
    assert!(desktop.core.workspace.chat(&existing).unwrap().is_none());
    let mut there = Transcript::open(&cloud.local, &existing).await;
    there
        .until("the phone's message on the Cloud computer", |entries| {
            entries
                .iter()
                .flat_map(|e| &e.parts)
                .any(|p| matches!(p, MessagePart::Text { text, .. } if text.contains("hello from the phone")))
                .then_some(())
        })
        .await;
    // A new plain session on it, named by device.
    let made = uuid::Uuid::new_v4().to_string();
    remote
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": made, "deviceId": cloud_id }),
        )
        .await
        .unwrap();
    wait_for(
        &mut chats,
        "the phone's session on the Cloud computer",
        |chats| {
            find(chats, &made)
                .filter(|chat| chat["deviceId"] == cloud_id.as_str())
                .map(|_| ())
        },
    )
    .await;
    // By chat id alone the host doesn't know the session in that view: the
    // send stays on the desktop (which starts a session of its own under
    // that id) and the Cloud computer never hears of it.
    let _ = old
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": made, "command": run_command("sneaky", own_folder()) }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let frame = first_item_with(
        &cloud.local,
        methods::WATCH_DOC_MESSAGES,
        json!({ "chatId": made }),
    )
    .await;
    let mut entries = Vec::new();
    apply_transcript_frame(&mut entries, serde_json::from_value(frame).unwrap()).unwrap();
    assert!(
        !entries
            .iter()
            .flat_map(|e| &e.parts)
            .any(|p| matches!(p, MessagePart::Text { text, .. } if text.contains("sneaky"))),
        "a phone without cloud reached the Cloud computer: {entries:?}"
    );

    // Cloud is not terminal or workspace there.
    assert_forbidden(
        remote
            .call(
                methods::OPEN_TERMINAL,
                json!({ "targetDeviceId": cloud_id, "cwd": "/" }),
            )
            .await,
        "terminal",
        "a terminal on the Cloud computer",
    );
    assert_forbidden(
        remote
            .call(
                methods::READ_WORKSPACE_FILE,
                json!({ "targetDeviceId": cloud_id, "path": "/etc/hosts" }),
            )
            .await,
        "workspace",
        "a file on the Cloud computer",
    );
    // The account's vault (its Cloud API keys and Claude plan token) is out
    // of reach through a Cloud computer's account calls, even with admin.
    let admin = pair(
        &desktop,
        "Admin phone",
        "ios",
        Scope::EVERY.into_iter().collect(),
    )
    .await;
    let admin_link = admin.resume(&desktop.addr).await.unwrap();
    for (client, method) in [
        (remote, methods::LIST_AGENT_ACCOUNTS),
        (admin_link.client(), methods::LIST_AGENT_ACCOUNTS),
        (admin_link.client(), methods::ACTIVATE_AGENT_ACCOUNT),
        (admin_link.client(), methods::FORGET_AGENT_ACCOUNT),
    ] {
        assert_forbidden(
            client
                .call(
                    method,
                    json!({
                        "targetDeviceId": cloud_id,
                        "cloudKeys": true,
                        "harness": "claude-code",
                        "accountId": "anthropic-key:k1",
                    }),
                )
                .await,
            "not available to paired devices",
            method,
        );
    }
    // The Cloud methods reach the engine. This desktop isn't signed in, so
    // the edge is never asked: Cloud is unavailable, and a Cloud session
    // says so (what never runs here: the edge).
    let list = remote
        .call(methods::CLOUD_COMPUTERS, json!({}))
        .await
        .unwrap();
    assert_eq!(list["available"], false, "{list}");
    let err = remote
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": uuid::Uuid::new_v4().to_string(), "cloud": true }),
        )
        .await
        .expect_err("no Cloud computer on an account that isn't signed in")
        .to_string();
    assert!(!err.starts_with("forbidden"), "{err}");
    assert!(
        err.contains(halterio_proto::cloud_chats::CLOUD_UNAVAILABLE),
        "{err}"
    );
    // The unsigned list didn't make the desktop forget its Cloud computer.
    assert!(desktop.core.peers.is_cloud_computer(&cloud_id));

    // Taking cloud away closes the phone's link.
    desktop
        .call(
            methods::UPDATE_PAIRED_DEVICE,
            json!({ "deviceId": phone.id, "scopes": Scopes::phone() }),
        )
        .await;
    within("the link to close", async {
        while devices.recv().await.is_some() {}
    })
    .await;
    let link = phone.resume(&desktop.addr).await.unwrap();
    let narrowed = first_item(link.client(), methods::WATCH_CHATS).await;
    assert!(find(&narrowed, &existing).is_none(), "{narrowed}");

    // Granting cloud while connected closes the link too: streams opened
    // without it would never list the Cloud computer's sessions. The phone
    // resumes into the wider view.
    let mut old_chats = old
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    assert!(old_chats.recv().await.is_some());
    desktop
        .call(
            methods::UPDATE_PAIRED_DEVICE,
            json!({ "deviceId": plain.id, "scopes": Scopes::phone().with(Scope::Cloud) }),
        )
        .await;
    within("the old phone's link to close", async {
        while old_chats.recv().await.is_some() {}
    })
    .await;
    drop(plain_link);
    let widened = plain.resume(&desktop.addr).await.unwrap();
    let mut chats = widened
        .client()
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    wait_for(&mut chats, "the Cloud session after the grant", |chats| {
        find(chats, &existing).map(|_| ())
    })
    .await;

    desktop.core.shutdown().await;
    cloud.core.shutdown().await;
}

/// A typed code: the controller shows the host's fingerprint while waiting,
/// and the host can only approve once its person confirmed it.
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_pairs_with_a_typed_code() {
    let host = Host::start().await;
    let controller = Controller::start().await;
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;

    let events = controller
        .add_host(
            &host,
            json!({ "code": offer["code"], "address": host.addr }),
        )
        .await;
    assert_eq!(events[0]["event"], "waiting", "{events:?}");
    let status = host.call(methods::REMOTE_STATUS, json!({})).await;
    assert_eq!(events[0]["fingerprint"], status["fingerprint"]);
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");

    // A wrong code fails with words, not a hang.
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let wrong = if offer["code"].as_str().unwrap().starts_with('A') {
        "BBBB-BBBB-BBBB"
    } else {
        "AAAA-AAAA-AAAA"
    };
    let mut events = controller
        .local
        .subscribe(
            methods::ADD_REMOTE_HOST,
            json!({ "code": wrong, "address": host.addr }),
        )
        .await
        .unwrap();
    // The code's secret is checked on the handshake's last message, which
    // the host reads after the request was sent: "waiting", then the refusal.
    let failed = wait_for(&mut events, "a wrong code", |event| {
        (event["event"] != "waiting").then(|| event.clone())
    })
    .await;
    assert_eq!(failed["event"], "failed", "{failed}");
    assert!(
        failed["message"]
            .as_str()
            .unwrap()
            .contains("didn't accept"),
        "{failed}"
    );
    controller.core.shutdown().await;
    host.core.shutdown().await;
}

/// Mesh M5 over a Direct Link: a paired computer queues a side chat's first
/// Run with a `WorktreeSpec` for the host's project. The host makes the
/// worktree on its own disk, runs there and stamps the chat; the controller
/// reads the checkout and removes the worktree through the link, as the MCP
/// server's `get_chat` and `archive_chat { remove_worktree }` do. The relay
/// half is `remote_worktree_on_run.rs`.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_makes_a_worktree_on_the_host() {
    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = controller
        .add_host(&host, json!({ "link": offer["uri"] }))
        .await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;

    // The host's project: a git repository on its disk.
    let root = host.dir.path().canonicalize().unwrap();
    let repo = root.join("project");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |cwd: &std::path::Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@test")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial"]);
    let worktrees = root.join("worktrees");
    host.call(
        methods::SET_WORKTREE_SETTINGS,
        json!({ "useCustomDirectory": true, "customDirectory": worktrees }),
    )
    .await;
    host.core
        .workspace
        .create_space(
            "host-project",
            &host_id,
            repo.to_str().unwrap(),
            Some("Project".into()),
            true,
        )
        .unwrap();

    let chat_id = uuid::Uuid::new_v4().to_string();
    controller
        .local
        .call(
            methods::MUTATE,
            json!({
                "op": "createChat", "chatId": chat_id, "deviceId": host_id,
                "spaceId": "host-project",
            }),
        )
        .await
        .unwrap();
    // Titled already, so the first turn's title doesn't rename the branch
    // while it is being read.
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "renameChat", "chatId": chat_id, "title": "Own worktree" }),
        )
        .await
        .unwrap();
    let mut command = run_command("work in your own worktree", &repo);
    command["request"]["worktree"] = json!(halterio_proto::WorktreeSpec {
        repo_path: repo.display().to_string(),
        base: "main".into(),
        space_id: Some("host-project".into()),
    });
    controller
        .local
        .call(
            methods::QUEUE_COMMAND,
            json!({ "chatId": chat_id, "targetDeviceId": host_id, "command": command }),
        )
        .await
        .unwrap();

    // The host made it, on its own disk, and the chat row says so.
    let chat = within("the host to stamp the worktree", async {
        loop {
            if let Some(chat) = host.core.workspace.chat(&chat_id).unwrap()
                && chat
                    .branch
                    .as_deref()
                    .is_some_and(|branch| branch.starts_with("halterio/"))
            {
                break chat;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let cwd = std::path::PathBuf::from(chat.cwd.clone().unwrap());
    assert!(cwd.starts_with(&worktrees), "{cwd:?}");
    assert!(cwd.join(".git").is_file(), "a linked worktree has a .git file");
    assert_eq!(git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");

    // The controller reads the checkout through the link, once the turn is
    // over and the worktree is free. The first turn's title renames the
    // branch, so it is read again here.
    let mut doc = Transcript::open(&controller.local, &chat_id).await;
    doc.until("the reply over the link", |entries| {
        last_reply(entries).filter(|reply| reply.contains(MOCK_TEXT))
    })
    .await;
    let branch = within("the branch to settle", async {
        loop {
            // Not `git(…)`: while the host renames the branch, HEAD can name
            // a ref that is briefly gone and rev-parse fails. Try again.
            let read = std::process::Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .current_dir(&cwd)
                .output()
                .unwrap();
            let branch = String::from_utf8_lossy(&read.stdout).trim().to_owned();
            let stamped = host.core.workspace.chat(&chat_id).unwrap().unwrap().branch;
            if read.status.success() && stamped.as_deref() == Some(branch.as_str()) {
                break branch;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(branch.starts_with("halterio/"), "{branch}");
    let checkout = controller
        .local
        .call(
            methods::GET_CHAT_CHECKOUT,
            json!({ "chatId": chat_id, "targetDeviceId": host_id }),
        )
        .await
        .unwrap();
    assert_eq!(checkout["kind"], "worktree", "{checkout}");
    assert_eq!(checkout["branch"], branch.as_str(), "{checkout}");
    // And removes it there.
    let removed = within("the worktree's removal", async {
        loop {
            match controller
                .local
                .call(
                    methods::REMOVE_CHAT_WORKTREE,
                    json!({ "chatId": chat_id, "force": false, "targetDeviceId": host_id }),
                )
                .await
            {
                Ok(removed) => break removed,
                // The turn's end can still hold the chat for a moment.
                Err(err) if err.to_string().contains("working") => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(err) => panic!("{err}"),
            }
        }
    })
    .await;
    assert_eq!(removed["branchDeleted"], true, "{removed}");
    assert!(!cwd.exists(), "the worktree is gone from the host's disk");
    assert!(git(&repo, &["branch", "--list", &branch]).is_empty());
    controller.core.shutdown().await;
    host.core.shutdown().await;
}

/// T16: a paired computer granted `terminal` opens a shell on the host and
/// drives it over the Direct Link, the way the terminal panel does for a
/// session there (`targetDeviceId` through the controller engine). Without
/// the scope it is refused; the machine's resource figures need only
/// `observe`, so a phone reads them too.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_with_the_terminal_scope_drives_a_shell_on_the_host() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;

    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = controller
        .add_host(&host, json!({ "link": offer["uri"] }))
        .await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;

    let usage = within(
        "MachineUsage over the link",
        controller
            .local
            .call(methods::MACHINE_USAGE, json!({ "targetDeviceId": host_id })),
    )
    .await
    .expect("observe is enough for MachineUsage");
    assert!(usage["cores"].as_u64().is_some_and(|n| n >= 1), "{usage}");
    assert!(usage["halterio"]["processes"].as_u64().is_some_and(|n| n >= 1), "{usage}");

    let cwd = host.dir.path().join("shell-here");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.canonicalize().unwrap().display().to_string();
    let open = json!({
        "chatId": "direct-link-terminal",
        "cols": 80,
        "rows": 24,
        "cwd": cwd,
        "targetDeviceId": host_id,
    });
    // A computer is offered `workspace`, never `terminal`, when it pairs.
    assert_forbidden(
        controller
            .local
            .call(methods::OPEN_TERMINAL, open.clone())
            .await,
        "terminal",
        "a terminal without the scope",
    );

    let paired = host.call(methods::LIST_PAIRED_DEVICES, json!({})).await;
    let device_id = paired["devices"][0]["id"].as_str().unwrap().to_string();
    host.call(
        methods::UPDATE_PAIRED_DEVICE,
        json!({ "deviceId": device_id, "scopes": Scopes::computer().with(Scope::Terminal) }),
    )
    .await;

    let session = within(
        "OpenTerminal over the link",
        controller.local.call(methods::OPEN_TERMINAL, open),
    )
    .await
    .expect("the terminal scope opens a shell");
    assert_eq!(session["cwd"].as_str(), Some(cwd.as_str()), "{session}");
    let terminal_id = session["id"].as_str().unwrap().to_string();
    let mut output = controller
        .local
        .subscribe(
            methods::SUBSCRIBE_TERMINAL,
            json!({ "terminalId": terminal_id, "targetDeviceId": host_id }),
        )
        .await
        .unwrap();
    controller
        .local
        .call(
            methods::WRITE_TERMINAL,
            json!({
                "terminalId": terminal_id,
                "data": BASE64.encode("echo d1rect-$((40+2)) && pwd\n"),
                "targetDeviceId": host_id,
            }),
        )
        .await
        .expect("write over the link");
    let mut transcript = Vec::new();
    within("the shell's answer", async {
        while let Some(item) = output.recv().await {
            if item["type"] == "data" {
                transcript.extend(BASE64.decode(item["data"].as_str().unwrap()).unwrap());
            }
            let text = String::from_utf8_lossy(&transcript);
            // The command's output, not its echo: the sum is worked out there.
            if text.contains("d1rect-42") && text.contains(&cwd) {
                return;
            }
        }
        panic!("terminal stream ended: {}", String::from_utf8_lossy(&transcript));
    })
    .await;
    controller
        .local
        .call(
            methods::RESIZE_TERMINAL,
            json!({ "terminalId": terminal_id, "cols": 120, "rows": 40, "targetDeviceId": host_id }),
        )
        .await
        .expect("resize over the link");
    controller
        .local
        .call(
            methods::CLOSE_TERMINAL,
            json!({ "terminalId": terminal_id, "targetDeviceId": host_id }),
        )
        .await
        .expect("close over the link");
    controller
        .local
        .call(
            methods::WRITE_TERMINAL,
            json!({
                "terminalId": terminal_id,
                "data": BASE64.encode("x"),
                "targetDeviceId": host_id,
            }),
        )
        .await
        .expect_err("a closed terminal takes no more input");

    // A phone holds `observe`: the figures, never the shell.
    let phone = pair(&host, "Test phone", "ios", Scopes::phone()).await;
    let link = phone.resume(&host.addr).await.unwrap();
    let usage = link
        .client()
        .call(methods::MACHINE_USAGE, json!({}))
        .await
        .expect("a phone reads MachineUsage");
    assert!(usage["cores"].as_u64().is_some(), "{usage}");
    assert_forbidden(
        link.client()
            .call(methods::OPEN_TERMINAL, json!({ "chatId": "x", "cols": 80, "rows": 24 }))
            .await,
        "terminal",
        "a phone's terminal",
    );
    drop(link);
    controller.core.shutdown().await;
    host.core.shutdown().await;
}

/// Wait until `done` holds, checking every few milliseconds.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    within(what, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// A bug whose session is on a paired computer: the host keeps a registry of
/// its own and decides what wakes the bug, so the bug's row and its switches
/// reach it as well as this account's registry (docs/design/hive.md §5).
#[tokio::test(flavor = "multi_thread")]
async fn a_bug_s_switches_reach_the_paired_computer_it_runs_on() {
    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let events = controller
        .add_host(&host, json!({ "link": offer["uri"] }))
        .await;
    assert_eq!(events.last().unwrap()["event"], "paired", "{events:?}");
    let mut hosts = controller
        .local
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    wait_for(&mut hosts, "a live link", |view| {
        (view["hosts"][0]["state"] == "connected").then_some(())
    })
    .await;
    let mut chats = controller
        .local
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let chat_id = uuid::Uuid::new_v4().to_string();
    controller
        .local
        .call(
            methods::MUTATE,
            json!({ "op": "createChat", "chatId": chat_id, "deviceId": host_id }),
        )
        .await
        .unwrap();
    wait_for(&mut chats, "the session on the host", |chats| {
        find(chats, &chat_id).map(|_| ())
    })
    .await;

    let mutate = |params: Value| controller.local.call(methods::MUTATE, params);
    mutate(json!({ "op": "setHiveBug", "chatId": chat_id, "species": "bee" }))
        .await
        .unwrap();
    let host_bug =
        || halterio_proto::hive::bug(&host.core.workspace.hive_bugs(), &chat_id).cloned();
    until("the bug's row on its host", || host_bug().is_some()).await;
    assert!(host_bug().unwrap().pull_request_news);

    // The pull request news switch: the host reads it in `hive_wake`.
    mutate(json!({ "op": "setHivePullRequestNews", "chatId": chat_id, "on": false }))
        .await
        .unwrap();
    until("pull request news off on the host", || {
        host_bug().is_some_and(|bug| !bug.pull_request_news)
    })
    .await;
    let here =
        halterio_proto::hive::bug(&controller.core.workspace.hive_bugs(), &chat_id).cloned();
    assert!(
        here.is_some_and(|bug| !bug.pull_request_news),
        "and in this account's row"
    );

    // Pausing it (H11): the host holds what would wake it.
    mutate(json!({ "op": "setHivePaused", "chatId": chat_id, "paused": true }))
        .await
        .unwrap();
    until("the bug paused on the host", || host_bug().is_some_and(|bug| bug.paused)).await;
    mutate(json!({ "op": "setHivePaused", "chatId": chat_id, "paused": false }))
        .await
        .unwrap();
    until("the bug resumed on the host", || host_bug().is_some_and(|bug| !bug.paused)).await;

    // Nothing tells a host a switch again, so it reaches the host first:
    // with the host away, the op fails and this account's row stays.
    host.core.shutdown().await;
    wait_for(&mut hosts, "the link down", |view| {
        (view["hosts"][0]["state"] != "connected").then_some(())
    })
    .await;
    let away = mutate(json!({ "op": "setHivePaused", "chatId": chat_id, "paused": true })).await;
    assert!(away.is_err(), "pausing with the host away: {away:?}");
    let away = mutate(json!({ "op": "setHivePullRequestNews", "chatId": chat_id, "on": true })).await;
    assert!(away.is_err(), "pull request news with the host away: {away:?}");
    let here =
        halterio_proto::hive::bug(&controller.core.workspace.hive_bugs(), &chat_id).cloned();
    assert!(
        here.is_some_and(|bug| !bug.paused && !bug.pull_request_news),
        "this account's row is as the host has it"
    );

    controller.core.shutdown().await;
}

/// A page a session runs on a paired computer opens here (docs/design/
/// cloud-computer.md, "Pages the session runs"): the controller lists the
/// host's dev server for that session and its own local address serves it,
/// over the Direct Link alone, with no account on either side.
#[tokio::test(flavor = "multi_thread")]
async fn a_paired_computer_opens_a_page_the_host_runs() {
    use halterio_preview::{mux, peer::Peers, proxy};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::sync::CancellationToken;

    struct NothingHere;
    #[async_trait]
    impl mux::Connector for NothingHere {
        async fn connect(&self, _: &str) -> anyhow::Result<mux::BoxIo> {
            anyhow::bail!("nothing runs on the controller")
        }
    }

    let host = Host::start().await;
    let controller = Controller::start().await;
    let host_id = host.core.device_id.clone();
    let offer = host.call(methods::BEGIN_PAIRING, json!({})).await;
    let mut events = controller
        .local
        .subscribe(methods::ADD_REMOTE_HOST, json!({ "link": offer["uri"] }))
        .await
        .unwrap();
    let pending = pending_request(&host.local).await;
    host.call(
        methods::APPROVE_PAIRING,
        json!({
            "requestId": pending["requestId"],
            "scopes": Scopes::computer().with(Scope::Terminal),
            "fingerprintConfirmed": pending["confirmFingerprint"],
        }),
    )
    .await;
    within("pairing", async {
        while events.recv().await.expect("pairing ended")["event"] != "paired" {}
    })
    .await;

    // A session on the host, and the dev server it left running there.
    let project = host.dir.path().join("site");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.canonicalize().unwrap();
    host.core
        .workspace
        .create_chat("page", None, Some(&host_id), None, Some(project.to_string_lossy().into_owned()))
        .unwrap();
    let body = "x".repeat(600_000);
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_port = server.local_addr().unwrap().port();
    let page = body.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = server.accept().await {
            let page = page.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read_u8().await {
                        Ok(byte) => head.push(byte),
                        Err(_) => return,
                    }
                }
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            });
        }
    });
    let mut listener = tokio::task::spawn_blocking(halterio_preview::discovery::listeners)
        .await
        .unwrap()
        .into_iter()
        .find(|l| l.address.port() == server_port)
        .expect("discovery sees the server");
    listener.address = ([127, 0, 0, 1], server_port).into();
    host.core
        .previews
        .catalog()
        .replace_local(vec![(project.clone(), listener)])
        .unwrap();

    // The session's page is listed on the controller, as the host's.
    let service = within("the host's page on the controller", async {
        loop {
            // Refused until the host's sessions arrived.
            if let Ok(mut previews) = controller
                .local
                .subscribe(methods::WATCH_PREVIEWS, json!({ "chatId": "page" }))
                .await
            {
                while let Some(snapshot) = previews.recv().await {
                    if let Some(service) = snapshot["services"].get(0) {
                        assert_eq!(snapshot["remote"], true);
                        return service.clone();
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert_eq!(service["deviceId"], host_id.as_str());
    assert_eq!(service["port"], server_port);

    // It opens through the controller's own local address. The proxy is
    // served on a free port here: 7331 may be a running app's.
    let stop = CancellationToken::new();
    let catalog = controller.core.previews.catalog().clone();
    let nothing: Arc<dyn mux::Connector> = Arc::new(NothingHere);
    let (peers, _signals) =
        Peers::new(controller.core.device_id.clone(), nothing.clone(), stop.clone());
    let (port, _serving) = proxy::serve(
        proxy::Router {
            catalog: catalog.clone(),
            local: mux::local(nothing, stop.clone()),
            peers,
            links: controller.core.previews.links(),
        },
        0,
        stop.clone(),
    )
    .await
    .unwrap();
    catalog.set_proxy_status(port, None);
    let hostname = service["hostname"].as_str().unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve(hostname, ([127, 0, 0, 1], port).into())
        .build()
        .unwrap();
    let url = format!("http://{hostname}:{port}/");
    let pages = futures::future::join_all((0..8).map(|_| async {
        client.get(&url).send().await.unwrap().text().await.unwrap()
    }));
    let pages = within("the pages over the link", pages).await;
    assert!(pages.iter().all(|page| *page == body), "every page arrives whole");

    // Any port of the host, found or not, under its own address: this
    // computer's browser goes through a proxy that makes localhost the host's.
    let hidden = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hidden_port = hidden.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = hidden.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                match socket.read_u8().await {
                    Ok(byte) => head.push(byte),
                    Err(_) => break,
                }
            }
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                head.len()
            );
            let _ = socket.write_all(answer.as_bytes()).await;
            let _ = socket.write_all(&head).await;
        }
    });
    let mut ways = controller
        .local
        .subscribe_scoped(methods::OPEN_COMPUTER_PROXY, json!({ "deviceId": host_id }))
        .await
        .unwrap();
    let way = ways.recv().await.unwrap();
    let through = reqwest::Proxy::all(format!("http://127.0.0.1:{}", way["port"]))
        .unwrap()
        .basic_auth(way["username"].as_str().unwrap(), way["password"].as_str().unwrap());
    let browser = reqwest::Client::builder().proxy(through).build().unwrap();
    let seen = within("the page at its own address", async {
        let url = format!("http://localhost:{hidden_port}/page");
        browser.get(url).send().await.unwrap().text().await.unwrap()
    })
    .await;
    assert!(seen.contains(&format!("localhost:{hidden_port}")), "{seen}");
    // Halterio's own port on the host stays closed.
    host.core.previews.reserve_port(hidden_port);
    let closed = browser
        .get(format!("http://localhost:{hidden_port}/page"))
        .send()
        .await
        .unwrap();
    assert_eq!(closed.status(), halterio_preview::computer_proxy::UNREACHABLE);
    // The last tab closed, the way is too.
    drop(ways);
    within("the way to close", async {
        let url = format!("http://localhost:{hidden_port}/page");
        while browser.get(&url).send().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // A device without the scope can't list or reach the host's servers.
    let phone = pair(&host, "Test phone", "ios", Scopes::phone()).await;
    let link = phone.resume(&host.addr).await.unwrap();
    assert_forbidden(
        link.client()
            .call(methods::SEND_PREVIEW_TUNNEL, json!({ "tunnelId": "t", "data": "" }))
            .await,
        "terminal",
        "a page tunnel without the scope",
    );
    // Nor may a paired device use this computer's own way elsewhere.
    assert!(
        link.client()
            .subscribe_checked(methods::OPEN_COMPUTER_PROXY, json!({ "deviceId": "any" }))
            .await
            .is_err()
    );
    // Nor is there one on this computer itself, or through the relay.
    assert!(
        host.local
            .call(methods::SEND_PREVIEW_TUNNEL, json!({ "tunnelId": "t", "data": "" }))
            .await
            .is_err()
    );

    // The host gone, so is its page.
    host.core.shutdown().await;
    within("the page to go with the host", async {
        while catalog.by_hostname(hostname).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    stop.cancel();
    controller.core.shutdown().await;
}
