//! A boot that starts nothing by itself (`halterio_engine::boot_hold`): a
//! copied data directory, `--no-resume`, and what each still lets through.
//! `run_recovery.rs`, `limit_resume.rs`, `turn_retry.rs`, `goals.rs` and
//! `send_later.rs` hold the ordinary boot, which picks all of it back up.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::stream::BoxStream;

use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, SessionCommandEntry, SessionCommandPayload,
    SessionCommandStatus, SessionDoc, SessionMessageEntry,
};
use halterio_engine::boot_hold::{self, BootStatus, HoldReason};
use halterio_engine::{
    Engine, EngineConfig, EngineCore, EngineProfile, HarnessRegistry, RunJournal, WorkspaceScope,
};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::goals::{GoalPause, GoalStatus};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};
use halterio_rpc::{memory_client, methods};
use halterio_sync::DocsStore;

const DEVICE: &str = "dev-hold";
const STORE: &str = "orgs/dev-org/dev-user";

/// Plays a turn by what its prompt says: "hold" streams and never ends,
/// "limit" stops on a usage limit, "flaky" on an overloaded provider, and
/// anything else completes. Writes every prompt down.
#[derive(Default, Clone)]
struct Agent {
    prompts: Arc<Mutex<Vec<String>>>,
    resets_at: Option<DateTime<Utc>>,
}

impl Agent {
    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Scripted"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.prompts.lock().unwrap().push(request.prompt.clone());
        let done = |status, error: Option<&str>| AgentEvent::Done {
            status,
            result: None,
            error: error.map(str::to_owned),
            session_id: Some("hs-1".into()),
        };
        let mut events = vec![AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "hs-1".into(),
            assistant_message_id: format!("a-{}", uuid::Uuid::new_v4()),
        }];
        let holds = request.prompt.contains("hold");
        if holds {
            events.push(AgentEvent::TextDelta {
                text: "working on it".into(),
            });
        } else if request.prompt.contains("limit") {
            events.push(AgentEvent::Error {
                message: "Claude usage limit reached — try again after the limit resets.".into(),
            });
            events.push(AgentEvent::LimitReached {
                resets_at: self.resets_at,
            });
            events.push(done(DoneStatus::Errored, None));
        } else if request.prompt.contains("flaky") {
            events.push(AgentEvent::Error {
                message: "Claude is overloaded right now — try again shortly.".into(),
            });
            events.push(done(DoneStatus::Errored, None));
        } else {
            events.push(AgentEvent::TextDelta {
                text: "done".into(),
            });
            events.push(done(DoneStatus::Completed, None));
        }
        let end = futures::stream::once(async move {
            if holds {
                controls.interrupt.cancelled().await;
            }
        })
        .filter_map(|()| async { None });
        Ok(futures::stream::iter(events.into_iter().map(Ok))
            .chain(end)
            .boxed())
    }
}

fn assemble(dir: &Path, agent: &Agent) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(agent.clone()));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env: Default::default(),
    }
}

fn run(core: &EngineCore, chat: &str, prompt: &str) {
    core.doc_host
        .queue_command(
            chat,
            SessionCommandPayload::Run {
                request: request(prompt),
                message_id: format!("m-{}", uuid::Uuid::new_v4()),
            },
        )
        .expect("queue run");
}

/// Titled, so the titler never runs a turn of its own.
fn create(core: &EngineCore, chat: &str) {
    if core.workspace.space("space").unwrap().is_none() {
        core.workspace
            .create_space("space", &core.device_id, "/tmp", None, false)
            .unwrap();
    }
    core.workspace
        .create_chat(chat, Some("space"), None, None, None)
        .unwrap();
    core.workspace.rename_chat(chat, chat).unwrap();
}

async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

/// Long enough for work that was (wrongly) started to reach the harness.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

fn status(core: &EngineCore, chat: &str) -> Option<SessionStatus> {
    core.sessions.session_status(chat).map(|s| s.status)
}

fn notes(core: &EngineCore, chat: &str) -> String {
    let entries = core
        .doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    entries
        .iter()
        .flat_map(|entry| &entry.parts)
        .filter_map(|part| match part {
            MessagePart::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to);
        } else if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), &to).unwrap();
        }
    }
}

/// What a kill -9 mid-turn leaves of `chat`, whose row exists already.
fn crash(dir: &Path, chat: &str) {
    let now = Utc::now().timestamp_millis();
    let entry = |id: &str, role, text: &str, created_at, status| SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }],
        created_at,
        device_id: DEVICE.into(),
        status: Some(status),
        continuation_of: None,
        duration_ms: None,
    };
    let doc = SessionDoc::init(chat).unwrap();
    doc.push_message(&entry(
        "u",
        MessageRole::User,
        "crashed work",
        now - 60_000,
        MessageStatus::Complete,
    ))
    .unwrap();
    doc.push_message(&entry(
        "a",
        MessageRole::Assistant,
        "half",
        now - 30_000,
        MessageStatus::Streaming,
    ))
    .unwrap();
    DocsStore::open(dir.join(STORE))
        .unwrap()
        .save_snapshot(chat, &doc.export_snapshot().unwrap())
        .unwrap();
    RunJournal::open(dir.join(STORE).join("journals"))
        .unwrap()
        .append(
            chat,
            &AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "hs-crash".into(),
                assistant_message_id: "a".into(),
            },
        )
        .unwrap();
}

/// A data directory with every kind of work an ordinary boot picks back up:
/// a crashed turn, one a shutdown cut off, a wait for a usage limit, a retry,
/// and a message scheduled for a time that has passed.
async fn unfinished(dir: &Path) -> Agent {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("device-id"), DEVICE).unwrap();
    let agent = Agent {
        resets_at: Some(Utc::now() + chrono::Duration::hours(1)),
        ..Agent::default()
    };
    let core = assemble(dir, &agent);
    for chat in ["crashed", "cut", "limited", "retried", "scheduled"] {
        create(&core, chat);
    }
    core.doc_host
        .queue_message_at(
            "scheduled",
            "scheduled work",
            Vec::new(),
            true,
            Some(Utc::now().timestamp_millis() + 1_200),
        )
        .unwrap();
    run(&core, "cut", "hold this work");
    run(&core, "limited", "limit work");
    run(&core, "retried", "flaky work");
    wait_for("the turns to get there", || {
        status(&core, "cut") == Some(SessionStatus::Working)
            && core.limit_resume.keeps("limited")
            && core.turn_retries.keeps("retried")
            && !notes(&core, "retried").is_empty()
    })
    .await;
    core.shutdown().await;
    drop(core);
    crash(dir, "crashed");
    let journals = dir.join(STORE).join("journals");
    let marks = std::fs::read_dir(journals)
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "shutdown"))
        .count();
    assert_eq!(marks, 1, "one turn the shutdown cut off");
    // The scheduled message comes due while nothing runs.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    agent.prompts.lock().unwrap().clear();
    agent
}

/// Let every waiting thing whose time can come, come.
async fn hours_later(core: &EngineCore) {
    let later = Utc::now() + chrono::Duration::hours(2);
    core.limit_resume.review(later, false).await;
    core.turn_retries.review(later).await;
    settle().await;
}

async fn assert_starts_nothing(core: &EngineCore, agent: &Agent, reason: HoldReason) {
    settle().await;
    hours_later(core).await;
    assert_eq!(agent.prompts(), Vec::<String>::new(), "no agent run starts");
    for chat in ["crashed", "cut"] {
        assert_eq!(status(core, chat), Some(SessionStatus::Idle), "{chat}");
    }
    assert!(
        notes(core, "crashed").contains("send a message to continue"),
        "{}",
        notes(core, "crashed")
    );
    let boot = boot_status(core).await;
    assert_eq!(boot.held, Some(reason));
    assert!(boot.resumed.is_empty());
    let mut interrupted: Vec<_> = boot
        .interrupted
        .iter()
        .map(|s| s.chat_id.as_str())
        .collect();
    interrupted.sort_unstable();
    assert_eq!(interrupted, ["crashed", "cut"]);
    assert_eq!(
        boot.interrupted[0].title.as_deref(),
        Some(boot.interrupted[0].chat_id.as_str())
    );
    assert!(
        core.limit_resume.keeps("limited"),
        "the wait is still there"
    );
    assert!(core.turn_retries.keeps("retried"), "so is the retry");
}

async fn boot_status(core: &EngineCore) -> BootStatus {
    memory_client(core.rpc_service())
        .call_as(methods::BOOT_STATUS, serde_json::json!({}))
        .await
        .expect("BootStatus")
}

async fn boot_act(core: &EngineCore, action: &str) -> BootStatus {
    memory_client(core.rpc_service())
        .call_as(methods::BOOT_ACT, serde_json::json!({ "action": action }))
        .await
        .expect("BootAct")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copied_profile_starts_nothing_until_it_is_adopted() {
    let tmp = tempfile::tempdir().unwrap();
    let (original, copy) = (tmp.path().join("original"), tmp.path().join("copy"));
    let agent = unfinished(&original).await;
    copy_dir(&original, &copy);

    let core = assemble(&copy, &agent);
    assert_starts_nothing(&core, &agent, HoldReason::Copy).await;

    // By hand, a session goes on where it stopped.
    run(&core, "crashed", "carry on");
    wait_for("the message to run", || !agent.prompts().is_empty()).await;
    assert_eq!(agent.prompts(), ["carry on"]);
    core.shutdown().await;
    drop(core);

    // Still a copy on its next boot, until somebody says otherwise.
    agent.prompts.lock().unwrap().clear();
    let core = assemble(&copy, &agent);
    settle().await;
    assert_eq!(boot_status(&core).await.held, Some(HoldReason::Copy));
    assert_eq!(agent.prompts(), Vec::<String>::new());
    assert_eq!(boot_act(&core, "release").await.held, None);
    wait_for("the scheduled message", || {
        agent.prompts() == ["scheduled work"]
    })
    .await;
    hours_later(&core).await;
    let mut prompts = agent.prompts();
    prompts.sort();
    assert_eq!(prompts, ["flaky work", "limit work", "scheduled work"]);
    core.shutdown().await;
    drop(core);

    // Adopted: an ordinary boot from here on.
    let core = assemble(&copy, &agent);
    assert_eq!(boot_status(&core).await.held, None);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_original_picks_its_work_back_up_and_says_which() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("original");
    let agent = unfinished(&dir).await;
    // An app update or a restart: the same folder, through a symlink.
    #[cfg(unix)]
    let dir = {
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        link
    };
    let core = assemble(&dir, &agent);
    wait_for("both turns and the message", || agent.prompts().len() >= 3).await;
    let boot = boot_status(&core).await;
    assert_eq!(boot.held, None);
    let mut resumed: Vec<_> = boot.resumed.iter().map(|s| s.chat_id.as_str()).collect();
    resumed.sort_unstable();
    assert_eq!(resumed, ["crashed", "cut"]);
    assert!(boot.interrupted.is_empty());
    // Said once: seen is seen, in every window.
    assert!(boot_act(&core, "seen").await.resumed.is_empty());
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asked_not_to_resume_the_original_starts_nothing_either() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("original");
    let agent = unfinished(&dir).await;
    boot_hold::ask(&dir);
    let core = assemble(&dir, &agent);
    assert_starts_nothing(&core, &agent, HoldReason::Asked).await;
    core.shutdown().await;
    boot_hold::forget_ask(&dir);
}

/// The limit, retry and scheduled-message books are the computer's, and Local
/// doesn't know the synced workspace's sessions: a visit there loses none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_visit_to_local_keeps_what_waits_in_the_synced_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("original");
    let agent = unfinished(&dir).await;
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(agent.clone()));
    let local = EngineCore::assemble_with_profile(
        EngineProfile::local(&dir).unwrap(),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    settle().await;
    hours_later(&local).await;
    assert_eq!(agent.prompts(), Vec::<String>::new());
    local.shutdown().await;
    drop(local);

    let core = assemble(&dir, &agent);
    hours_later(&core).await;
    for work in ["limit work", "flaky work", "scheduled work"] {
        wait_for(work, || agent.prompts().iter().any(|p| p == work)).await;
    }
    core.shutdown().await;
}

/// A session somebody speaks to is awake: its own retry comes, the others'
/// don't.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_the_person_uses_retries_on_its_own_again() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("original");
    let agent = unfinished(&dir).await;
    boot_hold::ask(&dir);
    let core = assemble(&dir, &agent);
    run(&core, "cut", "flaky again");
    wait_for("the turn to stop on the provider", || {
        core.turn_retries.keeps("cut")
    })
    .await;
    hours_later(&core).await;
    wait_for("its retry", || agent.prompts().len() == 2).await;
    assert_eq!(agent.prompts(), ["flaky again", "flaky again"]);
    core.shutdown().await;
    boot_hold::forget_ask(&dir);
}

/// A message sent while the last engine was going down is `Pending` in its
/// doc. A held boot leaves it so; a copy also leaves one that reaches it from
/// another device, where the original gets it too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_waited_or_came_from_elsewhere_stays_unsent() {
    let tmp = tempfile::tempdir().unwrap();
    let (original, copy) = (tmp.path().join("original"), tmp.path().join("copy"));
    std::fs::create_dir_all(&original).unwrap();
    std::fs::write(original.join("device-id"), DEVICE).unwrap();
    // The rows below carry no signature.
    std::fs::create_dir_all(original.join("remote")).unwrap();
    std::fs::write(
        original.join("remote/settings.json"),
        r#"{"olderAppsAllowed":true}"#,
    )
    .unwrap();
    let agent = Agent::default();
    let core = assemble(&original, &agent);
    create(&core, "chat");
    core.shutdown().await;
    drop(core);

    let pending = |id: &str, prompt: &str, issued_at: i64| SessionCommandEntry {
        id: id.into(),
        payload: SessionCommandPayload::Run {
            request: request(prompt),
            message_id: format!("m-{id}"),
        },
        issued_by: "phone".into(),
        issued_at,
        based_on: None,
        expires_at: None,
        status: SessionCommandStatus::Pending,
        resolution: None,
        agent: None,
    };
    let doc = SessionDoc::init("chat").unwrap();
    // A Stop for the original's turn: the copy, with nothing to stop, must
    // not be the one that calls it done.
    doc.queue_command(&SessionCommandEntry {
        payload: SessionCommandPayload::Interrupt {},
        ..pending("stop", "", Utc::now().timestamp_millis() - 1_000)
    })
    .unwrap();
    doc.queue_command(&pending(
        "old",
        "waited",
        Utc::now().timestamp_millis() - 1_000,
    ))
    .unwrap();
    DocsStore::open(original.join(STORE))
        .unwrap()
        .save_snapshot("chat", &doc.export_snapshot().unwrap())
        .unwrap();
    copy_dir(&original, &copy);

    let core = assemble(&copy, &agent);
    let handle = core.doc_host.open("chat").unwrap();
    handle
        .doc()
        .queue_command(&pending(
            "new",
            "from the phone",
            Utc::now().timestamp_millis() + 1_000,
        ))
        .unwrap();
    settle().await;
    assert_eq!(agent.prompts(), Vec::<String>::new());
    let open = || {
        let commands = handle.doc().read_commands().unwrap();
        commands
            .iter()
            .filter(|c| c.status == SessionCommandStatus::Pending)
            .count()
    };
    assert_eq!(open(), 3, "left for whoever may send them");
    boot_act(&core, "release").await;
    wait_for("both to go", || agent.prompts().len() == 2).await;
    wait_for("the Stop to be answered", || open() == 0).await;
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goal_keeps_still_until_the_hold_ends() {
    let tmp = tempfile::tempdir().unwrap();
    let (original, copy) = (tmp.path().join("original"), tmp.path().join("copy"));
    std::fs::create_dir_all(&original).unwrap();
    std::fs::write(original.join("device-id"), DEVICE).unwrap();
    let agent = Agent::default();
    let core = assemble(&original, &agent);
    create(&core, "goal");
    memory_client(core.rpc_service())
        .call(
            methods::GOAL,
            serde_json::json!({ "chatId": "goal", "action": { "kind": "set", "text": "hold on", "maxTurns": 9 } }),
        )
        .await
        .expect("set the goal");
    wait_for("the goal's first turn", || {
        status(&core, "goal") == Some(SessionStatus::Working)
    })
    .await;
    settle().await;
    core.shutdown().await;
    drop(core);
    copy_dir(&original, &copy);
    agent.prompts.lock().unwrap().clear();

    let core = assemble(&copy, &agent);
    let goal = || {
        core.workspace
            .sidebar_preferences_snapshot()
            .goals
            .into_iter()
            .find(|goal| goal.session_id == "goal")
            .expect("the goal is there")
    };
    settle().await;
    assert_eq!(agent.prompts(), Vec::<String>::new());
    // Not even paused: in a synced workspace that would pause the original's.
    assert_eq!(goal().status, GoalStatus::Active);
    boot_act(&core, "release").await;
    wait_for("the cut-off goal to pause, as after any restart", || {
        goal().reason == Some(GoalPause::Restarted)
    })
    .await;
    core.shutdown().await;
}

/// The whole engine, as the app and the daemon run it: automations and the
/// rest of the platform's loops wait too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_engine_starts_its_loops_on_release() {
    let tmp = tempfile::tempdir().unwrap();
    let config = EngineConfig {
        data_dir: tmp.path().join("data"),
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: Some("client_test".into()),
    };
    std::fs::create_dir_all(&config.data_dir).unwrap();
    let auth = Engine::build_auth(&config).await;
    let boot = |auth: halterio_engine::Auth| {
        let config = config.clone();
        async move {
            let profile = Engine::resolve_profile(&config, &auth, WorkspaceScope::Local)
                .unwrap()
                .unwrap();
            Engine::assemble_runtime(&config, auth, profile)
                .await
                .unwrap()
        }
    };
    let runtime = boot(auth.clone()).await;
    assert!(runtime.core().automations.is_running());
    runtime.shutdown().await;
    drop(runtime);

    halterio_engine::workspace_choice::open_local(&config.data_dir).unwrap();
    let runtime = boot(auth).await;
    assert!(!runtime.core().automations.is_running());
    boot_act(runtime.core(), "release").await;
    wait_for("the loops", || runtime.core().automations.is_running()).await;
    runtime.shutdown().await;
    // Local stays; the hold doesn't.
    assert!(halterio_engine::workspace_choice::stays_local(
        &config.data_dir
    ));
    assert!(
        !halterio_engine::boot_hold::BootHold::at_boot(&config.data_dir, WorkspaceScope::Local)
            .held()
    );
}

/// “Open Local” keeps the sign-in: the next start is Local, nothing goes to
/// the edge from there, and what needs the account says it isn't here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn staying_in_local_while_signed_in_reaches_no_edge() {
    let tmp = tempfile::tempdir().unwrap();
    let edge = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = EngineConfig {
        data_dir: tmp.path().join("data"),
        edge_url: format!("http://{}", edge.local_addr().unwrap()),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: Some("client_test".into()),
    };
    let calls = Arc::new(Mutex::new(0));
    let count = calls.clone();
    let edge = tokio::spawn(async move {
        while edge.accept().await.is_ok() {
            *count.lock().unwrap() += 1;
        }
    });
    std::fs::create_dir_all(&config.data_dir).unwrap();
    let session = config.data_dir.join("session.json");
    std::fs::write(
        &session,
        r#"{"refreshToken":"r","user":{"id":"user-1","email":"user@example.com"},"orgId":"org-1"}"#,
    )
    .unwrap();
    let auth = Engine::build_auth(&config).await;
    assert_eq!(
        Engine::initial_workspace_scope(&auth),
        WorkspaceScope::Synced
    );
    halterio_engine::workspace_choice::open_local(&config.data_dir).unwrap();
    assert_eq!(
        Engine::initial_workspace_scope(&auth),
        WorkspaceScope::Local
    );
    let profile = Engine::resolve_profile(&config, &auth, WorkspaceScope::Local)
        .unwrap()
        .unwrap();
    let runtime = Engine::assemble_runtime(&config, auth.clone(), profile)
        .await
        .unwrap();
    let client = memory_client(runtime.core().rpc_service());
    let held: BootStatus = serde_json::from_value(
        client
            .call(methods::BOOT_STATUS, serde_json::json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(held.held, Some(HoldReason::Local));
    let cloud = client
        .call(methods::CLOUD_STATUS, serde_json::json!({}))
        .await;
    assert_eq!(cloud.unwrap()["available"], false);
    create(runtime.core(), "local");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        *calls.lock().unwrap(),
        0,
        "nothing goes to the edge from Local"
    );
    // A sign-out ends the choice with the sign-in.
    client
        .call(methods::SIGN_OUT, serde_json::json!({}))
        .await
        .unwrap();
    assert!(!session.exists());
    assert!(!halterio_engine::workspace_choice::stays_local(
        &config.data_dir
    ));
    // What waited in Local waits on, signed out.
    assert_eq!(
        boot_hold::kept_for(&config.data_dir, WorkspaceScope::Local),
        Some(HoldReason::Local)
    );
    runtime.shutdown().await;
    edge.abort();
}
