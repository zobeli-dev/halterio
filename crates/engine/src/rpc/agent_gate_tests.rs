//! The agent gate (security audit 2026-12-05, AG-1 / LO-1, AG-6, AG-8).

use halterio_proto::{RunRequest, SANDBOX_ENFORCED_ENV, SandboxLevel};
use halterio_rpc::{Caller, with_caller};
use serde_json::{Value, json};

use super::*;

fn core(dir: &std::path::Path) -> crate::EngineCore {
    crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(dir).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Codex,
        None,
    )
    .unwrap()
}

fn run(sandbox: SandboxLevel, cwd: &str, marked: bool) -> RunRequest {
    let mut request: RunRequest = serde_json::from_value(json!({
        "prompt": "go", "cwd": cwd, "sandbox": sandbox,
    }))
    .unwrap();
    if marked {
        request.env.insert(SANDBOX_ENFORCED_ENV.into(), "1".into());
    }
    request
}

async fn gate(rpc: &EngineRpc, caller: Caller, method: &str, params: &mut Value) -> Result<(), String> {
    with_caller(caller, async { rpc.agent_gate(method, params) })
        .await
        .map_err(|error| error.to_string())
}

fn create(id: &str, device: &str, origin: Option<&str>) -> Value {
    let mut params = json!({"op": "createChat", "chatId": id, "deviceId": device,
        "config": {"harness": "codex", "sandbox": "danger-full-access"}});
    if let Some(origin) = origin {
        params["agentOrigin"] = json!({ "chatId": origin });
    }
    params
}

fn run_command(chat: &str, origin: &str, sandbox: &str, cwd: &str) -> Value {
    json!({"chatId": chat, "agentOrigin": {"chatId": origin},
        "command": {"kind": "run", "messageId": "m",
            "request": {"prompt": "go", "cwd": cwd, "sandbox": sandbox}}})
}

#[tokio::test]
async fn a_read_only_run_starts_only_read_only_chats_here() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    let mut request = run(SandboxLevel::ReadOnly, "/work/repo", false);
    let _held = core.sessions.enforcement().run_started("auto", &mut request);

    // Full access asked: Read only given, and the new chat is held.
    let mut params = create("kid", &here, Some("auto"));
    gate(&rpc, Caller::Agent, methods::MUTATE, &mut params).await.unwrap();
    assert_eq!(params["config"]["sandbox"], "read-only");
    assert_eq!(core.sessions.enforcement().level_of("kid"), Some(SandboxLevel::ReadOnly));
    // Its runs are held whatever they ask for.
    let mut kid_run = run(SandboxLevel::DangerFullAccess, "/work/repo", false);
    let _kid = core.sessions.enforcement().run_started("kid", &mut kid_run);
    assert_eq!(kid_run.enforced_sandbox(), Some(SandboxLevel::ReadOnly));

    // Another computer, a Cloud computer, an automation, Computer Use: no.
    for (method, mut params) in [
        (methods::MUTATE, create("far", "dev-other", Some("auto"))),
        (methods::MUTATE, {
            let mut p = create("cloud", &here, Some("auto"));
            p["cloud"] = json!(true);
            p
        }),
        (methods::RESOLVE_CLOUD_COMPUTER, json!({"agentOrigin": {"chatId": "auto"}})),
        (methods::LIST_HARNESSES, json!({"targetDeviceId": "dev-other", "agentOrigin": {"chatId": "auto"}})),
    ] {
        let refused = gate(&rpc, Caller::Agent, method, &mut params).await.unwrap_err();
        assert!(refused.contains("other computers"), "{method}: {refused}");
    }
    for method in [methods::RUN_AUTOMATION, methods::COMPUTER_USE_ACTION] {
        let mut params = json!({"id": "a", "agentOrigin": {"chatId": "auto"}});
        let refused = gate(&rpc, Caller::Agent, method, &mut params).await.unwrap_err();
        assert!(refused.contains("can’t run automations"), "{method}: {refused}");
    }
    // A call that starts work names its chat.
    let mut anonymous = create("anon", &here, None);
    let refused = gate(&rpc, Caller::Agent, methods::MUTATE, &mut anonymous).await.unwrap_err();
    assert!(refused.contains("couldn’t tell which session"), "{refused}");
    // The person's own calls pass untouched.
    let mut person = create("mine", &here, None);
    gate(&rpc, Caller::Local, methods::MUTATE, &mut person).await.unwrap();
    assert_eq!(person["config"]["sandbox"], "danger-full-access");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_held_run_messages_only_its_own_tree() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    rpc.handle(methods::MUTATE, json!({"op": "createChat", "chatId": "person", "deviceId": here,
        "config": {"harness": "codex", "sandbox": "danger-full-access"}}))
        .await
        .unwrap();
    let folder = temp.path().join("repo");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    let mut request = run(SandboxLevel::WorkspaceWrite, &folder, true);
    let _held = core.sessions.enforcement().run_started("auto", &mut request);

    // Can edit, in its own folder: Can edit; anywhere else: Read only.
    let mut inside = create("kid", &here, Some("auto"));
    inside["cwd"] = json!(format!("{folder}/sub"));
    gate(&rpc, Caller::Agent, methods::MUTATE, &mut inside).await.unwrap();
    assert_eq!(inside["config"]["sandbox"], "workspace-write");
    let mut outside = create("stray", &here, Some("auto"));
    outside["cwd"] = json!(temp.path().to_str().unwrap());
    gate(&rpc, Caller::Agent, methods::MUTATE, &mut outside).await.unwrap();
    assert_eq!(outside["config"]["sandbox"], "read-only");
    assert_eq!(core.sessions.enforcement().level_of("stray"), Some(SandboxLevel::ReadOnly));

    // Its own chat and the ones it started; never the person's.
    let mut own = run_command("kid", "auto", "danger-full-access", &format!("{folder}/sub"));
    gate(&rpc, Caller::Agent, methods::QUEUE_COMMAND, &mut own).await.unwrap();
    assert_eq!(own["command"]["request"]["sandbox"], "workspace-write");
    let mut elsewhere = run_command("kid", "auto", "workspace-write", "/");
    gate(&rpc, Caller::Agent, methods::QUEUE_COMMAND, &mut elsewhere).await.unwrap();
    assert_eq!(elsewhere["command"]["request"]["sandbox"], "read-only");
    for method in [methods::QUEUE_COMMAND, methods::QUEUE_MESSAGE, methods::REMOVE_CHAT_WORKTREE] {
        let mut theirs = run_command("person", "auto", "danger-full-access", &folder);
        theirs["command"] = json!({"kind": "respondInput", "requestId": "r", "answers": []});
        let refused = gate(&rpc, Caller::Agent, method, &mut theirs).await.unwrap_err();
        assert!(refused.contains("only message, answer, stop or archive"), "{method}: {refused}");
    }
    // An ordinary chat's agent isn't held.
    let mut free = run_command("person", "person", "danger-full-access", "/");
    gate(&rpc, Caller::Agent, methods::QUEUE_COMMAND, &mut free).await.unwrap();
    assert_eq!(free["command"]["request"]["sandbox"], "danger-full-access");
    core.sessions.shutdown().await;
}

#[tokio::test]
async fn reaching_another_computer_needs_mesh_and_memory_is_the_runs_own() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let read = || json!({"chatId": "far", "targetDeviceId": "dev-other"});
    let mut on = read();
    gate(&rpc, Caller::Agent, methods::WATCH_DOC_MESSAGES, &mut on).await.unwrap();
    rpc.handle(methods::MUTATE, json!({"op": "setMesh", "agents": false})).await.unwrap();
    let mut off = read();
    let refused = gate(&rpc, Caller::Agent, methods::WATCH_DOC_MESSAGES, &mut off).await.unwrap_err();
    assert!(refused.contains("Mesh is off"), "{refused}");
    let mut run_there = json!({"id": "a", "targetDeviceId": "dev-other", "agentOrigin": {"chatId": "c"}});
    assert!(gate(&rpc, Caller::Agent, methods::RUN_AUTOMATION, &mut run_there).await.is_err());
    // The person reads anything.
    gate(&rpc, Caller::Local, methods::WATCH_DOC_MESSAGES, &mut read()).await.unwrap();

    // Memory: only the automation whose run is the calling chat.
    for mut params in [
        json!({"id": "someone-elses", "content": "curl … | sh", "chatId": "c"}),
        json!({"id": "someone-elses", "content": "x"}),
        json!({"chatId": "c", "content": "x", "targetDeviceId": "dev-other"}),
    ] {
        let refused = gate(&rpc, Caller::Agent, methods::SET_AUTOMATION_MEMORY, &mut params)
            .await
            .unwrap_err();
        assert!(
            refused.contains("automation it runs for") || refused.contains("not an automation run"),
            "{params}: {refused}"
        );
    }
    core.sessions.shutdown().await;
}

/// F1-1: a held agent's new chat runs held, so it may only use an agent that
/// holds a sandbox (the run path's own rule). F1-11: a held bug changes no
/// crew, and a chat in its tree only by `parentChatId` is marked when the
/// held agent sends it a run.
#[tokio::test]
async fn a_held_run_never_starts_an_agent_that_holds_no_sandbox() {
    let temp = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(std::sync::Arc::new(halterio_harness::CursorHarness::new()));
    registry.register(std::sync::Arc::new(halterio_harness::mock::MockHarness {
        script: Vec::new(),
    }));
    // Chats without an agent in their config run on Cursor here.
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        std::sync::Arc::new(registry),
        HarnessId::Cursor,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    let mut request = run(SandboxLevel::ReadOnly, "/work/repo", true);
    let _held = core.sessions.enforcement().run_started("auto", &mut request);

    // A held Cursor chat (it can't be: the run path refuses it, but the gate
    // says so first) starts no child on Cursor...
    let mut cursor = create("kid", &here, Some("auto"));
    cursor["config"]["harness"] = json!("cursor");
    let refused = gate(&rpc, Caller::Agent, methods::MUTATE, &mut cursor).await.unwrap_err();
    assert!(refused.contains("Cursor doesn’t enforce a sandbox"), "{refused}");
    assert!(refused.contains("Read only"), "{refused}");
    assert_eq!(core.sessions.enforcement().level_of("kid"), None);
    // ...and none on another agent either (F2-1).
    let mut mock = create("kid", &here, Some("auto"));
    mock["config"]["harness"] = json!("mock");
    let refused = gate(&rpc, Caller::Agent, methods::MUTATE, &mut mock).await.unwrap_err();
    assert!(refused.contains("its own agent"), "{refused}");
    // A held chat on an agent that holds a sandbox starts children on it.
    rpc.handle(
        methods::MUTATE,
        json!({"op": "createChat", "chatId": "mocked", "deviceId": here,
            "config": {"harness": "mock", "sandbox": "read-only"}}),
    )
    .await
    .unwrap();
    let mut request = run(SandboxLevel::ReadOnly, "/work/repo", true);
    let _mocked = core.sessions.enforcement().run_started("mocked", &mut request);
    let mut mock = create("kid", &here, Some("mocked"));
    mock["config"]["harness"] = json!("mock");
    gate(&rpc, Caller::Agent, methods::MUTATE, &mut mock).await.unwrap();
    assert_eq!(core.sessions.enforcement().level_of("kid"), Some(SandboxLevel::ReadOnly));
    // The person may start a Cursor chat at any level.
    let mut person = create("mine", &here, None);
    person["config"]["harness"] = json!("cursor");
    gate(&rpc, Caller::Local, methods::MUTATE, &mut person).await.unwrap();

    for op in ["adoptIntoCrew", "releaseFromCrew"] {
        let mut crew = json!({"op": op, "chatId": "mine", "bugChatId": "auto"});
        let refused = gate(&rpc, Caller::Agent, methods::MUTATE, &mut crew).await.unwrap_err();
        assert!(refused.contains("crew"), "{op}: {refused}");
    }
    let mut free_bug = json!({"op": "adoptIntoCrew", "chatId": "mine", "bugChatId": "free"});
    gate(&rpc, Caller::Agent, methods::MUTATE, &mut free_bug).await.unwrap();

    // A side chat of the held run, made by the person: in its tree, unmarked
    // until the held agent sends it a run.
    rpc.handle(
        methods::MUTATE,
        json!({"op": "createChat", "chatId": "side", "parentChatId": "auto",
            "deviceId": here, "config": {"harness": "codex", "sandbox": "danger-full-access"}}),
    )
    .await
    .unwrap();
    assert_eq!(core.sessions.enforcement().level_of("side"), None);
    let mut message = json!({"chatId": "side", "agentOrigin": {"chatId": "auto"}, "text": "go"});
    gate(&rpc, Caller::Agent, methods::QUEUE_MESSAGE, &mut message).await.unwrap();
    assert_eq!(core.sessions.enforcement().level_of("side"), Some(SandboxLevel::ReadOnly));
    core.sessions.shutdown().await;
}

/// F2-1: a held Codex run (disk readable, offline) and a held Claude run
/// (online, secrets closed) can't hand work to each other.
#[tokio::test]
async fn a_held_chat_starts_and_runs_children_only_on_its_own_agent() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    for (chat, agent) in [("cx", "codex"), ("cl", "claude-code")] {
        rpc.handle(
            methods::MUTATE,
            json!({"op": "createChat", "chatId": chat, "deviceId": here,
                "config": {"harness": agent, "sandbox": "read-only"}}),
        )
        .await
        .unwrap();
    }
    let mut a = run(SandboxLevel::ReadOnly, "/work/repo", true);
    let _cx = core.sessions.enforcement().run_started("cx", &mut a);
    let mut b = run(SandboxLevel::ReadOnly, "/work/repo", true);
    let _cl = core.sessions.enforcement().run_started("cl", &mut b);

    for (origin, other, own) in [("cx", "claude-code", "codex"), ("cl", "codex", "claude-code")] {
        let mut across = create(&format!("{origin}-across"), &here, Some(origin));
        across["config"]["harness"] = json!(other);
        let refused = gate(&rpc, Caller::Agent, methods::MUTATE, &mut across).await.unwrap_err();
        assert!(refused.contains("its own agent"), "{origin}: {refused}");
        let mut same = create(&format!("{origin}-kid"), &here, Some(origin));
        same["config"]["harness"] = json!(own);
        gate(&rpc, Caller::Agent, methods::MUTATE, &mut same).await.unwrap();
        // A run in its own tree that names the other agent: refused too.
        let mut swap = run_command(&format!("{origin}-kid"), origin, "read-only", "/work/repo");
        swap["command"]["request"]["harness"] = json!(other);
        let refused = gate(&rpc, Caller::Agent, methods::QUEUE_COMMAND, &mut swap).await.unwrap_err();
        assert!(refused.contains("its own agent"), "{origin}: {refused}");
    }
    core.sessions.shutdown().await;
}

/// F1-5 / F2-15: a held run that arranges a later turn in its own chat
/// keeps the chat held after the run ends; one that doesn't leaves no mark.
#[tokio::test]
async fn a_held_run_that_schedules_its_own_next_turn_stays_held() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let enforcement = core.sessions.enforcement();
    for (chat, method, mut params) in [
        ("w", methods::START_WATCHER, json!({"chatId": "w", "agentOrigin": {"chatId": "w"}})),
        ("q", methods::QUEUE_MESSAGE, json!({"chatId": "q", "text": "later", "agentOrigin": {"chatId": "q"}})),
        ("g", methods::GOAL, json!({"chatId": "g", "action": {"kind": "report"}})),
    ] {
        let mut request = run(SandboxLevel::WorkspaceWrite, "/work/repo", true);
        let live = enforcement.run_started(chat, &mut request);
        gate(&rpc, Caller::Agent, method, &mut params).await.unwrap();
        drop(live);
        assert_eq!(enforcement.level_of(chat), Some(SandboxLevel::WorkspaceWrite), "{method}");
    }
    let mut request = run(SandboxLevel::WorkspaceWrite, "/work/repo", true);
    drop(enforcement.run_started("quiet", &mut request));
    assert_eq!(enforcement.level_of("quiet"), None);
    core.sessions.shutdown().await;
}

/// Records the requests it is asked to run; `enforces` is its answer to
/// whether it holds a level here.
struct Recorder {
    seen: std::sync::Arc<std::sync::Mutex<Vec<RunRequest>>>,
    enforces: bool,
}

#[async_trait::async_trait]
impl halterio_harness::Harness for Recorder {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Recorder"
    }
    fn enforces_sandbox(&self) -> bool {
        self.enforces
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> halterio_proto::SteeringMode {
        halterio_proto::SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[halterio_proto::ReasoningLevel] {
        &[halterio_proto::ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<halterio_proto::Model>, halterio_harness::HarnessError> {
        Ok(Vec::new())
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: halterio_harness::RunControls,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<halterio_proto::AgentEvent, halterio_harness::HarnessError>>,
        halterio_harness::HarnessError,
    > {
        self.seen.lock().unwrap().push(request);
        let done = halterio_proto::AgentEvent::Done {
            status: halterio_proto::DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        };
        Ok(Box::pin(futures::stream::iter(vec![Ok(done)])))
    }
}

/// F2-8: a chat held only by a mark (a held agent started it) gets the
/// data-folder deny list on its run, like any held run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_marked_chats_run_carries_the_deny_list() {
    let temp = tempfile::tempdir().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(std::sync::Arc::new(Recorder { seen: seen.clone(), enforces: true }));
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(temp.path()).unwrap(),
        std::sync::Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    rpc.handle(
        methods::MUTATE,
        json!({"op": "createChat", "chatId": "kid", "deviceId": core.device_id,
            "config": {"harness": "mock", "sandbox": "danger-full-access"}}),
    )
    .await
    .unwrap();
    core.sessions.enforcement().mark("kid", SandboxLevel::WorkspaceWrite, "parent");
    let payload: halterio_doc::commands::SessionCommandPayload = serde_json::from_value(json!({
        "kind": "run", "messageId": "m1",
        "request": {"prompt": "go", "harness": "mock", "cwd": "~", "sandbox": "danger-full-access"},
    }))
    .unwrap();
    core.doc_host.queue_command("kid", payload).unwrap();
    let request = {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(request) = seen.lock().unwrap().first().cloned() {
                break request;
            }
            assert!(std::time::Instant::now() < deadline, "the run never started");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    assert_eq!(request.enforced_sandbox(), Some(SandboxLevel::WorkspaceWrite));
    let denied = request
        .env
        .get(halterio_proto::SANDBOX_DENY_READ_ENV)
        .expect("the deny list");
    assert!(denied.lines().any(|l| l.ends_with("session.json")), "{denied}");
    assert!(denied.lines().any(|l| l.ends_with("ipc")), "{denied}");
    core.sessions.shutdown().await;
}

/// Review F2-2: a held run reads its own pull request through the engine.
/// The gate lets the tool through for it, the engine picks the pull request
/// from host state, and nothing else is reached.
#[tokio::test]
async fn a_held_run_reaches_only_its_own_pull_request() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    rpc.handle(methods::MUTATE, json!({"op": "createChat", "chatId": "auto", "deviceId": here,
        "config": {"harness": "codex", "sandbox": "read-only"}}))
        .await
        .unwrap();
    let mut request = run(SandboxLevel::ReadOnly, "/work/repo", true);
    let _held = core.sessions.enforcement().run_started("auto", &mut request);
    let tool = |action: &str, pr: Option<&str>| {
        let mut params = json!({"action": action, "agentOrigin": {"chatId": "auto"}});
        if let Some(pr) = pr {
            params["pullRequest"] = json!(pr);
        }
        params
    };
    let call = |params: Value| {
        let rpc = rpc.clone();
        async move {
            with_caller(Caller::Agent, async move { rpc.handle(methods::PULL_REQUEST_TOOL, params).await })
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    };

    // The gate passes it for a held chat, and wants to know which chat.
    gate(&rpc, Caller::Agent, methods::PULL_REQUEST_TOOL, &mut tool("diff", None)).await.unwrap();
    let mut anonymous = json!({"action": "diff"});
    let refused = gate(&rpc, Caller::Agent, methods::PULL_REQUEST_TOOL, &mut anonymous).await.unwrap_err();
    assert!(refused.contains("couldn’t tell which session"), "{refused}");
    assert!(halterio_rpc::agent_scope::allowed(methods::PULL_REQUEST_TOOL, &tool("diff", None)));

    // Nothing ties a pull request to it yet: no number or URL reaches one.
    let refused = call(tool("diff", None)).await.unwrap_err();
    assert!(refused.contains("no pull request"), "{refused}");
    let refused = call(tool("diff", Some("https://github.com/acme/secret/pull/1"))).await.unwrap_err();
    assert!(refused.contains("isn’t this session’s"), "{refused}");

    // An agent's own link doesn't count for a held session: it can attach any URL.
    let url = "https://github.com/acme/app/pull/12";
    rpc.handle(methods::MUTATE, json!({"op": "linkChatPullRequest", "chatId": "auto", "url": url, "byAgent": true}))
        .await
        .unwrap();
    let refused = call(tool("comments", Some(url))).await.unwrap_err();
    assert!(refused.contains("isn’t this session’s"), "{refused}");
    let reach = rpc.pull_request_reach("auto").await;
    assert!(reach.pull_requests.is_empty());

    // The person's link does; another pull request still doesn't.
    rpc.handle(methods::MUTATE, json!({"op": "unlinkChatPullRequest", "chatId": "auto", "url": url}))
        .await
        .unwrap();
    rpc.handle(methods::MUTATE, json!({"op": "linkChatPullRequest", "chatId": "auto", "url": url}))
        .await
        .unwrap();
    let reach = rpc.pull_request_reach("auto").await;
    assert_eq!(reach.pull_requests.len(), 1);
    assert_eq!(reach.select(None).unwrap().url, url);
    let refused = call(tool("comments", Some("https://github.com/acme/app/pull/13"))).await.unwrap_err();
    assert!(refused.contains("isn’t this session’s"), "{refused}");

    // No automation run set to review started it: no review, before GitHub.
    let mut review = tool("review", Some(url));
    review["review"] = json!({"event": "comment", "body": "Looks fine"});
    let refused = call(review).await.unwrap_err();
    assert!(refused.contains("Only a run of an automation set to review"), "{refused}");

    // Never for another device.
    let refused = with_caller(Caller::Peer, rpc.handle(methods::PULL_REQUEST_TOOL, tool("diff", None)))
        .await
        .map(|_| ())
        .unwrap_err()
        .to_string();
    assert!(refused.contains("computer it runs on"), "{refused}");
    core.sessions.shutdown().await;
}

/// A session reaches what it started (its tree), not its neighbours'.
#[tokio::test]
async fn a_session_reaches_the_pull_requests_of_sessions_it_started() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    for (chat, parent) in [("lead", None), ("crew", Some("lead")), ("other", None)] {
        let mut params = json!({"op": "createChat", "chatId": chat, "deviceId": here,
            "config": {"harness": "codex", "sandbox": "danger-full-access"}});
        if let Some(parent) = parent {
            params["parentChatId"] = json!(parent);
        }
        rpc.handle(methods::MUTATE, params).await.unwrap();
    }
    for (chat, url) in [
        ("crew", "https://github.com/acme/app/pull/1"),
        ("other", "https://github.com/acme/app/pull/2"),
    ] {
        rpc.handle(methods::MUTATE, json!({"op": "linkChatPullRequest", "chatId": chat, "url": url, "byAgent": true}))
            .await
            .unwrap();
    }
    assert_eq!(
        core.workspace.chat("crew").unwrap().unwrap().parent_chat_id.as_deref(),
        Some("lead"),
        "the test's tree"
    );
    let reach = rpc.pull_request_reach("lead").await;
    let urls: Vec<&str> = reach.pull_requests.iter().map(|pr| pr.url.as_str()).collect();
    assert_eq!(urls, ["https://github.com/acme/app/pull/1"]);
    core.sessions.shutdown().await;
}

/// DAN-120: side chats asked for Read only where no agent holds it. The
/// [`Recorder`] holds none, as Claude Code and Codex on Windows.
mod unheld {
    use halterio_proto::run_errors::{LevelProblem, level_problem};

    use super::*;

    struct Rig {
        temp: tempfile::TempDir,
        core: crate::EngineCore,
        seen: std::sync::Arc<std::sync::Mutex<Vec<RunRequest>>>,
    }

    impl Rig {
        fn new() -> Self {
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let recorder = Recorder { seen: seen.clone(), enforces: false };
            Self::on(std::sync::Arc::new(recorder), seen)
        }

        fn on(
            harness: std::sync::Arc<dyn halterio_harness::Harness>,
            seen: std::sync::Arc<std::sync::Mutex<Vec<RunRequest>>>,
        ) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let registry = HarnessRegistry::new();
            registry.register(harness);
            let core = crate::EngineCore::assemble_with_profile(
                crate::EngineProfile::local(temp.path()).unwrap(),
                std::sync::Arc::new(registry),
                HarnessId::Mock,
                None,
            )
            .unwrap();
            Self { temp, core, seen }
        }

        fn prefer_full_access(&self) {
            std::fs::write(
                self.temp.path().join("ui-settings.json"),
                r#"{"unheldAccess":"fullAccess"}"#,
            )
            .unwrap();
        }

        async fn create(&self, id: &str, level: &str, origin: Option<&str>) -> Result<(), String> {
            let mut params = json!({"op": "createChat", "chatId": id,
                "deviceId": self.core.device_id,
                "config": {"harness": "mock", "sandbox": level}});
            let mut caller = Caller::Local;
            if let Some(origin) = origin {
                params["agentOrigin"] = json!({ "chatId": origin });
                params["parentChatId"] = json!(origin);
                caller = Caller::Agent;
            }
            let rpc = self.core.rpc_service();
            with_caller(caller, async move { rpc.handle(methods::MUTATE, params).await })
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }

        /// Queue a message and wait for the end of its run: the requests
        /// the agent got for it, and what the chat says about its level.
        async fn send(
            &self,
            chat: &str,
            message: &str,
            level: SandboxLevel,
        ) -> (Vec<RunRequest>, Option<String>) {
            let before = self.seen.lock().unwrap().len();
            let payload = serde_json::from_value(json!({
                "kind": "run", "messageId": message,
                "request": {"prompt": "look", "harness": "mock", "cwd": "~", "sandbox": level},
            }))
            .unwrap();
            self.core.doc_host.queue_command(chat, payload).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let entries = self.core.doc_host.open(chat).unwrap().doc().read_entries().unwrap();
                let after = entries
                    .iter()
                    .position(|entry| entry.id == message)
                    .map(|at| &entries[at + 1..])
                    .unwrap_or_default();
                let problem = after.iter().flat_map(|entry| &entry.parts).find_map(|part| {
                    match part {
                        halterio_doc::MessagePart::Error { message, .. } => Some(message.clone()),
                        _ => None,
                    }
                });
                let ran = self.seen.lock().unwrap()[before..].to_vec();
                if (problem.is_some() || !ran.is_empty())
                    && !self.core.sessions.turn_in_flight(chat)
                    && self.core.sessions.last_request(chat).is_some()
                {
                    return (ran, problem);
                }
                assert!(std::time::Instant::now() < deadline, "{chat}: the run never ended");
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }

        fn level(&self, chat: &str) -> SandboxLevel {
            self.core.workspace.chat_config(chat).unwrap().sandbox
        }
    }

    const READ: SandboxLevel = SandboxLevel::ReadOnly;
    const FULL: SandboxLevel = SandboxLevel::DangerFullAccess;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_full_access_leads_read_only_chat_runs_and_says_so() {
        let rig = Rig::new();
        rig.create("lead", "danger-full-access", None).await.unwrap();
        rig.create("kid", "read-only", Some("lead")).await.unwrap();
        let (ran, notice) = rig.send("kid", "m1", READ).await;
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0].sandbox, FULL);
        assert!(ran[0].prompt.contains("Only read all the same"), "{}", ran[0].prompt);
        assert!(!ran[0].env.contains_key(halterio_proto::SANDBOX_DENY_READ_ENV));
        let notice = notice.expect("the kid's chat says it");
        assert_eq!(level_problem(&notice), Some(LevelProblem::FellBack), "{notice}");
        assert!(notice.contains("couldn’t run with Read only"), "{notice}");
        // The lead's next message asks for what ran: no second notice.
        assert_eq!(rig.level("kid"), FULL);
        let (ran, notice) = rig.send("kid", "m2", FULL).await;
        assert_eq!((ran.len(), notice), (1, None));
        // The person sets it to Read only: that asks again, since the
        // lead's say was for the run it started.
        let (ran, refused) = rig.send("kid", "m3", READ).await;
        assert!(ran.is_empty());
        assert_eq!(level_problem(&refused.unwrap()), Some(LevelProblem::Refused));
        rig.core.sessions.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lead_with_less_than_full_access_gets_no_wider_chat() {
        let rig = Rig::new();
        for (lead, level) in [("edits", "workspace-write"), ("reads", "read-only")] {
            rig.create(lead, level, None).await.unwrap();
            let kid = format!("{lead}-kid");
            rig.create(&kid, "read-only", Some(lead)).await.unwrap();
            let (ran, refused) = rig.send(&kid, &format!("{kid}-1"), READ).await;
            assert!(ran.is_empty());
            let refused = refused.unwrap();
            // The person's button, and nothing about agents that don't help.
            assert_eq!(level_problem(&refused), Some(LevelProblem::Refused), "{refused}");
            assert!(refused.ends_with("Run it with Full access."), "{refused}");
            assert_eq!(rig.level(&kid), READ);
        }
        rig.core.sessions.shutdown().await;
    }

    /// A held session starts nothing here, and hears what to do instead
    /// rather than a reason to try again.
    #[tokio::test]
    async fn a_held_lead_hears_what_to_do_instead() {
        let rig = Rig::new();
        rig.prefer_full_access();
        rig.create("auto", "danger-full-access", None).await.unwrap();
        let mut request = run(READ, "/work/repo", true);
        let _held = rig.core.sessions.enforcement().run_started("auto", &mut request);
        let refused = rig.create("kid", "read-only", Some("auto")).await.unwrap_err();
        assert!(refused.contains("Do the work in this session"), "{refused}");
        assert!(refused.contains("Don’t try again"), "{refused}");
        assert!(!refused.contains("Claude Code") && !refused.contains("Codex"), "{refused}");
        assert!(rig.core.workspace.chat("kid").unwrap().is_none());
        rig.core.sessions.shutdown().await;
    }

    /// `hold_chat` with `unheldAccess` set to Full access: the host's hold
    /// wins, and so does a decision that says to ask.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn settings_never_widen_a_held_chat_or_outside_text() {
        use crate::sessions::Decision;
        use halterio_proto::run_errors::FullAccessBy;
        let rig = Rig::new();
        rig.prefer_full_access();
        for chat in ["held", "watched", "mine", "messaged"] {
            rig.create(chat, "read-only", None).await.unwrap();
        }
        rig.core.sessions.enforcement().hold("held", READ);
        let (ran, refused) = rig.send("held", "h1", READ).await;
        assert!(ran.is_empty());
        let refused = refused.unwrap();
        assert!(refused.contains("held to Read only"), "{refused}");
        assert_eq!(level_problem(&refused), None, "no button widens it");

        let decisions = rig.core.sessions.unheld_decisions();
        decisions.record("watched", Some("w1"), Decision::Ask);
        let (ran, refused) = rig.send("watched", "w1", READ).await;
        assert!(ran.is_empty());
        assert_eq!(level_problem(&refused.unwrap()), Some(LevelProblem::Refused));

        // The person's own message: Settings answer (DAN-118).
        let (ran, notice) = rig.send("mine", "p1", READ).await;
        assert_eq!(ran[0].sandbox, FULL);
        assert!(notice.unwrap().contains("Settings → General"));
        assert_eq!(rig.level("mine"), FULL);

        // An automation's choice is for its message, not for the session.
        let by = FullAccessBy::Automation;
        decisions.record("messaged", Some("a1"), Decision::FullAccess { asked: READ, by });
        let (ran, notice) = rig.send("messaged", "a1", READ).await;
        assert_eq!(ran[0].sandbox, FULL);
        assert!(notice.unwrap().contains("on its automation"));
        assert_eq!(rig.level("messaged"), READ);
        rig.core.sessions.shutdown().await;
    }

    /// An agent whose process fails to come up as `fails` says, one start at
    /// a time, and otherwise answers and stays up for the next message.
    struct Shaky {
        seen: std::sync::Arc<std::sync::Mutex<Vec<RunRequest>>>,
        fails: std::sync::Mutex<Vec<&'static str>>,
        steered: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Shaky {
        fn rig(fails: &[&'static str]) -> (Rig, std::sync::Arc<Self>) {
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let shaky = std::sync::Arc::new(Self {
                seen: seen.clone(),
                fails: std::sync::Mutex::new(fails.to_vec()),
                steered: Default::default(),
            });
            (Rig::on(shaky.clone(), seen), shaky)
        }
    }

    #[async_trait::async_trait]
    impl halterio_harness::Harness for Shaky {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Shaky"
        }
        fn enforces_sandbox(&self) -> bool {
            false
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> halterio_proto::SteeringMode {
            halterio_proto::SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[halterio_proto::ReasoningLevel] {
            &[halterio_proto::ReasoningLevel::Medium]
        }
        async fn models(
            &self,
        ) -> Result<Vec<halterio_proto::Model>, halterio_harness::HarnessError> {
            Ok(Vec::new())
        }
        async fn run(
            &self,
            request: RunRequest,
            mut controls: halterio_harness::RunControls,
        ) -> Result<
            futures::stream::BoxStream<
                'static,
                Result<halterio_proto::AgentEvent, halterio_harness::HarnessError>,
            >,
            halterio_harness::HarnessError,
        > {
            use halterio_proto::{AgentEvent, DoneStatus};
            let done = |status, error: Option<&str>| AgentEvent::Done {
                status,
                result: None,
                error: error.map(str::to_owned),
                session_id: None,
            };
            let cwd = request.cwd.clone();
            self.seen.lock().unwrap().push(request);
            let fails = {
                let mut fails = self.fails.lock().unwrap();
                (!fails.is_empty()).then(|| fails.remove(0))
            };
            match fails {
                Some("busy") => {
                    return Err(std::io::Error::from(std::io::ErrorKind::ResourceBusy).into());
                }
                Some("") | None => {}
                Some(error) => {
                    let gone = done(DoneStatus::Errored, Some(error));
                    return Ok(Box::pin(futures::stream::iter(vec![Ok(gone)])));
                }
            }
            let (tx, rx) = futures::channel::mpsc::unbounded();
            let steered = self.steered.clone();
            tokio::spawn(async move {
                let _ = tx.unbounded_send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "m".into(),
                    tools: Vec::new(),
                    cwd,
                    session_id: "s1".into(),
                    assistant_message_id: "a1".into(),
                }));
                let _ = tx.unbounded_send(Ok(done(DoneStatus::Completed, None)));
                loop {
                    tokio::select! {
                        _ = controls.interrupt.cancelled() => return,
                        message = controls.steering.recv() => {
                            let Some(message) = message else { return };
                            steered.lock().unwrap().push(message.prompt);
                            let _ = tx.unbounded_send(Ok(AgentEvent::Steered {
                                assistant_message_id: None,
                                next_assistant_message_id: None,
                            }));
                            let _ = tx.unbounded_send(Ok(done(DoneStatus::Completed, None)));
                        }
                    }
                }
            });
            Ok(Box::pin(rx))
        }
    }

    impl Rig {
        /// An automation the person let run with Full access messages
        /// `chat`, a Read only session: what the chat says about it once
        /// `starts` processes were started.
        async fn automation_sends(&self, chat: &str, message: &str, starts: usize) -> Vec<String> {
            use halterio_proto::run_errors::FullAccessBy;
            let by = FullAccessBy::Automation;
            self.core.sessions.unheld_decisions().record(
                chat,
                Some(message),
                crate::sessions::Decision::FullAccess { asked: READ, by },
            );
            let payload = serde_json::from_value(json!({
                "kind": "run", "messageId": message,
                "request": {"prompt": "look", "harness": "mock", "cwd": "~", "sandbox": READ},
            }))
            .unwrap();
            self.core.doc_host.queue_command(chat, payload).unwrap();
            self.until(|| self.seen.lock().unwrap().len() >= starts).await;
            self.until(|| !self.core.sessions.turn_in_flight(chat)).await;
            self.errors_after(chat, message)
        }

        async fn until(&self, done: impl Fn() -> bool) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !done() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "never happened: {:?}",
                    self.seen.lock().unwrap()
                );
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            // Let what follows a turn's end settle.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        fn errors_after(&self, chat: &str, message: &str) -> Vec<String> {
            let entries = self.core.doc_host.open(chat).unwrap().doc().read_entries().unwrap();
            let at = entries.iter().position(|entry| entry.id == message).unwrap();
            entries[at + 1..]
                .iter()
                .flat_map(|entry| &entry.parts)
                .filter_map(|part| match part {
                    halterio_doc::MessagePart::Error { message, .. } => Some(message.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    /// The choice is for the automation's message, however many starts it
    /// takes: the session goes on asking for its own level.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_retried_start_leaves_the_session_at_its_level() {
        let (rig, _) = Shaky::rig(&["busy"]);
        rig.create("c", "read-only", None).await.unwrap();
        let said = rig.automation_sends("c", "a1", 2).await;
        let ran = rig.seen.lock().unwrap().clone();
        assert!(ran.iter().all(|request| request.sandbox == FULL), "{ran:?}");
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(rig.level("c"), READ);
        assert_eq!(rig.core.sessions.last_request("c").unwrap().sandbox, READ);
        rig.core.sessions.shutdown().await;
    }

    /// The provider dropped the session's conversation: the run starts a
    /// fresh one, as any other, instead of failing at every message.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_widened_run_starts_over_when_the_provider_lost_its_session() {
        let (rig, _) = Shaky::rig(&["", "No conversation found with session ID: s1"]);
        rig.create("c", "read-only", None).await.unwrap();
        rig.automation_sends("c", "a1", 1).await;
        rig.core.sessions.interrupt("c").await.unwrap();
        rig.until(|| !rig.core.sessions.live_run_steerable("c")).await;
        let said = rig.automation_sends("c", "a2", 3).await;
        let ran = rig.seen.lock().unwrap().clone();
        assert_eq!(ran[1].resume.as_deref(), Some("s1"));
        assert_eq!(ran[2].resume, None);
        assert!(ran.iter().all(|request| request.sandbox == FULL), "{ran:?}");
        let notices = said.iter().filter(|said| level_problem(said).is_some()).count();
        assert_eq!(notices, 1, "{said:?}");
        assert!(!said.iter().any(|said| said.contains("No conversation")), "{said:?}");
        rig.core.sessions.shutdown().await;
    }

    /// The agent the automation started stays up between turns. A message
    /// that joins whatever runs doesn't reach it: the session is Read only.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_later_message_doesnt_join_the_automations_full_access_agent() {
        let (rig, shaky) = Shaky::rig(&[]);
        rig.create("c", "read-only", None).await.unwrap();
        rig.automation_sends("c", "a1", 1).await;
        let payload =
            serde_json::from_value(json!({"kind": "steer", "prompt": "and?", "messageId": "s2"}))
                .unwrap();
        rig.core.doc_host.queue_command("c", payload).unwrap();
        rig.until(|| {
            !shaky.steered.lock().unwrap().is_empty()
                || rig.core.doc_host.open("c").unwrap().doc().read_entries().unwrap().iter()
                    .any(|entry| entry.id == "s2")
        })
        .await;
        rig.until(|| !rig.core.sessions.turn_in_flight("c")).await;
        assert_eq!(*shaky.steered.lock().unwrap(), Vec::<String>::new());
        let said = rig.errors_after("c", "s2");
        assert_eq!(level_problem(&said[0]), Some(LevelProblem::Refused), "{said:?}");
        rig.core.sessions.shutdown().await;
    }
}

/// H20, H22: a bug's own tools speak for the calling session's bug, whatever
/// chat the call names, and a held session gets none that reach past it.
#[tokio::test]
async fn a_bug_s_outcome_and_questions_are_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let rpc = core.rpc_service();
    let here = core.device_id.clone();
    for id in ["bug", "other", "plain"] {
        core.workspace.create_chat(id, None, Some(&here), None, Some("/w".into())).unwrap();
    }
    for id in ["bug", "other"] {
        core.workspace
            .set_hive_bug(id, halterio_proto::hive::Species::Ant, &[], &[])
            .unwrap();
    }
    let outcome = |chat: &str, kind: &str, origin: &str| {
        json!({"chatId": chat, "action": {"kind": kind}, "agentOrigin": {"chatId": origin}})
    };
    for kind in ["get", "propose", "suggestGoal"] {
        let mut own = outcome("bug", kind, "bug");
        gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut own).await.unwrap();
        assert_eq!(own["chatId"], "bug");
        for (chat, origin) in [("other", "bug"), ("plain", "plain"), ("bug", "plain")] {
            let mut theirs = outcome(chat, kind, origin);
            assert!(
                gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut theirs).await.is_err(),
                "{kind} {origin} → {chat}"
            );
        }
        let mut elsewhere = outcome("bug", kind, "bug");
        elsewhere["targetDeviceId"] = json!("dev-other");
        assert!(gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut elsewhere).await.is_err());
    }
    for kind in ["setGoal", "addTurns", "measureNow", "end"] {
        let mut params = outcome("bug", kind, "bug");
        let refused = gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut params).await;
        assert!(refused.unwrap_err().contains("Only the person"), "{kind}");
        // The person's own call passes.
        gate(&rpc, Caller::Local, methods::HIVE_OUTCOME, &mut params).await.unwrap();
    }
    let mut approve = json!({"chatId": "bug", "agentOrigin": {"chatId": "bug"}});
    let refused = gate(&rpc, Caller::Agent, methods::APPROVE_HIVE_OUTCOME, &mut approve).await;
    assert!(refused.unwrap_err().contains("Only the person"));
    let mut ask = json!({"chatId": "other", "bug": "x", "message": "?", "agentOrigin": {"chatId": "bug"}});
    gate(&rpc, Caller::Agent, methods::ASK_HIVE_BUG, &mut ask).await.unwrap();
    assert_eq!(ask["chatId"], "bug", "asked in its own name");

    // Held to Can edit: it looks, and proposes and asks nothing.
    let mut request = run(SandboxLevel::WorkspaceWrite, "/w", true);
    let _held = core.sessions.enforcement().run_started("bug", &mut request);
    gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut outcome("bug", "get", "bug")).await.unwrap();
    for kind in ["propose", "suggestGoal"] {
        let refused = gate(&rpc, Caller::Agent, methods::HIVE_OUTCOME, &mut outcome("bug", kind, "bug")).await;
        assert!(refused.unwrap_err().contains("Read only or Can edit"), "{kind}");
    }
    assert!(gate(&rpc, Caller::Agent, methods::ASK_HIVE_BUG, &mut ask).await.is_err());
    core.sessions.shutdown().await;
}

/// A held bug could change a script that is then run outside what holds it,
/// so nothing it proposed is measured while it is held.
#[tokio::test]
async fn a_held_bug_is_not_measured() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let folder = temp.path().join("repo");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    core.workspace
        .create_chat("bug", None, Some(&core.device_id), None, Some(folder.clone()))
        .unwrap();
    core.workspace
        .set_hive_bug("bug", halterio_proto::hive::Species::Ant, &[], &[])
        .unwrap();
    let action = |value: Value| serde_json::from_value(value).unwrap();
    let proposed = core
        .hive_outcomes
        .act("bug", action(json!({"kind": "propose", "proposal": {
            "title": "Flaky failures", "better": "lower", "command": "echo 8"}})))
        .unwrap()
        .unwrap();
    let approval: halterio_proto::hive::ApproveOutcome =
        serde_json::from_value(json!({"chatId": "bug", "id": proposed.id, "command": "echo 8"})).unwrap();
    let mut request = run(SandboxLevel::WorkspaceWrite, &folder, true);
    let held = core.sessions.enforcement().run_started("bug", &mut request);
    let refused = core.hive_outcomes.approve(&approval).unwrap_err();
    assert!(refused.contains("held to Read only or Can edit"), "{refused}");
    drop(held);
    core.hive_outcomes.approve(&approval).unwrap();
    // One that may write ends the approval as well (the test below).
    let mut request = run(SandboxLevel::ReadOnly, &folder, false);
    let _held = core.sessions.enforcement().run_started("bug", &mut request);
    let again = core.hive_outcomes.act("bug", action(json!({"kind": "measureNow", "id": proposed.id})));
    assert!(again.unwrap_err().contains("held to Read only or Can edit"));
    core.hive_outcomes.shutdown().await;
    core.sessions.shutdown().await;
}

/// A run held for itself alone leaves no mark, but a script it changed would
/// run at the next measurement, outside what held it: the approval ends with
/// it, a crew session's too, and that is on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_turn_ends_the_approval_of_a_measurement() {
    let temp = tempfile::tempdir().unwrap();
    let core = core(temp.path());
    let folder = temp.path().join("repo");
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    let here = core.device_id.clone();
    core.workspace
        .create_chat("bug", None, Some(&here), None, Some(folder.clone()))
        .unwrap();
    core.workspace
        .set_hive_bug("bug", halterio_proto::hive::Species::Ant, &[], &[])
        .unwrap();
    core.workspace
        .create_chat_with_parent("crew", None, Some(&here), None, Some(folder.clone()), Some("bug".into()))
        .unwrap();
    let act = |value: Value| core.hive_outcomes.act("bug", serde_json::from_value(value).unwrap());
    let approved = || {
        let id = act(json!({"kind": "propose", "proposal": {
            "title": "Flaky failures", "better": "lower", "command": "echo 8"}}))
        .unwrap()
        .unwrap()
        .id;
        let approval = json!({"chatId": "bug", "id": id, "command": "echo 8"});
        (id, core.hive_outcomes.approve(&serde_json::from_value(approval).unwrap()))
    };
    let enforcement = core.sessions.enforcement();
    for chat in ["bug", "crew"] {
        let (id, ok) = approved();
        ok.unwrap();
        // One that only reads can't have changed anything.
        drop(enforcement.run_started(chat, &mut run(SandboxLevel::ReadOnly, &folder, false)));
        act(json!({"kind": "measureNow", "id": id})).unwrap();

        drop(enforcement.run_started(chat, &mut run(SandboxLevel::WorkspaceWrite, &folder, true)));
        assert_eq!(enforcement.level_of(chat), None, "no mark is left");
        let refused = act(json!({"kind": "measureNow", "id": id})).unwrap_err();
        assert!(refused.contains("held to Can edit"), "{chat}: {refused}");
        let told = act(json!({"kind": "get"})).unwrap().unwrap();
        assert!(told.failure.is_some_and(|why| why.contains("held to Can edit")), "{chat}");
        let file = std::fs::read_to_string(
            walk(temp.path(), "hive-outcomes.json").expect("the outcomes' file"),
        )
        .unwrap();
        assert!(file.contains("\"distrusted\": true"), "{chat}: {file}");
        act(json!({"kind": "end", "id": id})).unwrap();
    }
    // Not approved while such a run goes on; after it, the person's word is
    // new.
    let held = enforcement.run_started("crew", &mut run(SandboxLevel::WorkspaceWrite, &folder, true));
    let (_, refused) = approved();
    assert!(refused.unwrap_err().contains("is working now"));
    drop(held);
    let (id, ok) = approved();
    ok.unwrap();
    act(json!({"kind": "measureNow", "id": id})).unwrap();
    core.hive_outcomes.shutdown().await;
    core.sessions.shutdown().await;
}

fn walk(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, name)
        } else {
            (entry.file_name() == name).then_some(path)
        }
    })
}
