//! Side chats report back to their parent (Phase 7, O3), end to end through
//! the engine: children are started the way the MCP server starts them (a
//! Run whose agent is the parent), run on a harness that answers at once,
//! and the parent's report arrives as a Run. The parent's waits go through
//! the MCP server itself. A child whose prompt asks for it reports a result
//! mid-turn (O5) the way its MCP server's `report_result` does.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use serde_json::json;

const REPORT: &str = "[Report from a Halterio side chat you started";

/// Answers every prompt at once and records it. A prompt that starts with
/// `report:` also reports a result, through the engine's RPC as the chat's
/// MCP server would, between its reply and the end of the turn.
struct Echo(
    Arc<Mutex<Vec<String>>>,
    Arc<OnceLock<Arc<halterio_rpc::RpcClient>>>,
);

#[async_trait]
impl Harness for Echo {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Echo"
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
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.0.lock().unwrap().push(request.prompt.clone());
        let first = request.prompt.lines().next().unwrap_or_default().to_owned();
        let report = first.strip_prefix("report:").map(|summary| {
            let env = &request
                .mcp
                .as_ref()
                .expect("the run carries the MCP server")
                .env;
            (
                self.1.get().expect("the rig set the client").clone(),
                env["HALTERIO_CHAT_ID"].clone(),
                env.get("HALTERIO_PARENT_CHAT_ID").cloned(),
                summary.trim().to_owned(),
            )
        });
        let reply = futures::stream::iter(vec![Ok(AgentEvent::TextDelta {
            text: format!("done with: {first}"),
        })]);
        let done = futures::stream::once(async move {
            if let Some((client, chat, parent, summary)) = report {
                assert!(parent.is_some(), "a side chat's server knows its parent");
                client
                    .call(
                        halterio_rpc::methods::REPORT_SIDE_CHAT_RESULT,
                        json!({
                            "chatId": chat, "status": "done", "summary": summary,
                            "artifacts": { "branch": "halterio/notes", "files": ["notes.txt"] },
                        }),
                    )
                    .await
                    .expect("the result is stored");
            }
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })
        });
        Ok(reply.chain(done).boxed())
    }
}

fn mock_config() -> ChatConfig {
    ChatConfig {
        account: None,
        harness: HarnessId::Mock,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: SandboxLevel::WorkspaceWrite,
    }
}

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    parent: Tools,
    _dir: tempfile::TempDir,
}

const PROJECT: &str = "space-wake";

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let client = Arc::new(OnceLock::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Echo(prompts.clone(), client.clone())));
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    // Runs carry the Halterio MCP server's env only when a port is served;
    // nothing dials it here.
    core.sessions.set_ipc_port(27698);
    let _ = client.set(Arc::new(halterio_rpc::memory_client(core.rpc_service())));
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    core.workspace
        .create_space(
            PROJECT,
            &core.device_id,
            work.to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    core.workspace
        .create_chat("parent", Some(PROJECT), None, None, None)
        .unwrap();
    core.workspace.rename_chat("parent", "Lead").unwrap();
    core.workspace
        .set_chat_config("parent", &mock_config())
        .unwrap();
    let parent = Tools::new(Arc::new(Halterio::with_client(
        halterio_rpc::memory_client(core.rpc_service()),
        Origin {
            chat_id: Some("parent".into()),
            device_id: Some(core.device_id.clone()),
        },
    )));
    Rig {
        core,
        prompts,
        parent,
        _dir: dir,
    }
}

impl Rig {
    fn reports(&self) -> Vec<String> {
        self.prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.starts_with(REPORT) || p.starts_with("[Reports from"))
            .cloned()
            .collect()
    }

    fn run(&self, prompt: &str) -> SessionCommandPayload {
        SessionCommandPayload::Run {
            request: RunRequest {
                account: None,
                mcp: None,
                prompt: prompt.into(),
                harness: Some(HarnessId::Mock),
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: self.core.workspace.space(PROJECT).unwrap().unwrap().path,
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: false,
                attachments: Vec::new(),
                resume: None,
                worktree: None,
                env: Default::default(),
            },
            message_id: uuid::Uuid::new_v4().to_string(),
        }
    }

    /// A side chat of the parent, started by the parent agent as
    /// `create_chat` does (the mock harness isn't offered to agents).
    async fn child(&self, title: &str, prompt: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.core
            .workspace
            .create_chat_with_parent(
                &id,
                Some(PROJECT),
                None,
                Some(mock_config()),
                None,
                Some("parent".into()),
            )
            .unwrap();
        self.core.workspace.rename_chat(&id, title).unwrap();
        self.core
            .doc_host
            .queue_command_with_transfers(
                &id,
                self.run(prompt),
                Vec::new(),
                Some(halterio_proto::mesh::AgentOrigin {
                    device_id: self.core.device_id.clone(),
                    chat_id: Some("parent".into()),
                }),
            )
            .unwrap();
        id
    }

    async fn wait_for_reports(&self, count: usize) -> Vec<String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let reports = self.reports();
            if reports.len() >= count {
                return reports;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no report; prompts: {:#?}",
                self.prompts.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_the_parent_started_reports_back_once() {
    let rig = rig();
    let child = rig.child("Fix the tests", "fix the tests").await;
    // Between the child's end and the report, the parent is about to start
    // (DAN-130 asks).
    let owed = async {
        while !rig.core.parent_wake.owes("parent") {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), owed)
        .await
        .expect("a report is owed");
    let reports = rig.wait_for_reports(1).await;
    assert!(!rig.core.parent_wake.owes("parent"), "it went out");
    let report = &reports[0];
    assert!(report.contains("Side chat \"Fix the tests\""), "{report}");
    assert!(
        report.contains(&format!("chat {child}, finished its turn")),
        "{report}"
    );
    assert!(report.contains("done with: fix the tests"), "{report}");
    // Once: the parent's own report turn and later sweeps add nothing.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports().len(), 1, "{:#?}", rig.prompts.lock().unwrap());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn children_that_finish_together_wake_the_parent_once() {
    let rig = rig();
    rig.child("One", "first job").await;
    rig.child("Two", "second job").await;
    let reports = rig.wait_for_reports(1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let reports = if rig.reports().len() > reports.len() {
        rig.reports()
    } else {
        reports
    };
    assert_eq!(reports.len(), 1, "{reports:#?}");
    assert!(
        reports[0].starts_with("[Reports from 2 Halterio side chats"),
        "{}",
        reports[0]
    );
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_that_returned_the_result_means_no_report() {
    let rig = rig();
    let child = rig.child("Waited on", "quick job").await;
    // The turn ends, and the parent's wait returns it inside the window in
    // which the report is still held back for siblings.
    let mut sessions = rig.core.sessions.watch_sessions();
    tokio::time::timeout(
        Duration::from_secs(10),
        sessions.wait_for(|rows| {
            rows.iter()
                .any(|s| s.chat_id == child && s.last_turn_outcome.is_some())
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let waited = rig
        .parent
        .call(
            "wait_for_chats",
            json!({ "chats": [child], "timeout_secs": 20 }),
        )
        .await
        .unwrap();
    assert_eq!(
        waited["settled"][0]["turn"]["outcome"], "completed",
        "{waited}"
    );
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports(), Vec::<String>::new());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_person_typed_into_the_child_is_not_reported() {
    let rig = rig();
    let child = rig.child("Shared", "parent's job").await;
    rig.wait_for_reports(1).await;
    // The person takes over: a Run with no agent behind it.
    rig.core
        .doc_host
        .queue_command(&child, rig.run("the person's own question"))
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !rig
        .prompts
        .lock()
        .unwrap()
        .iter()
        .any(|p| p.contains("the person's own question"))
    {
        if tokio::time::Instant::now() >= deadline {
            let commands = rig
                .core
                .doc_host
                .open(&child)
                .unwrap()
                .doc()
                .read_commands()
                .unwrap();
            panic!(
                "the typed run never ran: {:#?}\nsessions: {:#?}",
                commands
                    .iter()
                    .map(|c| (c.kind(), c.status, c.resolution.clone(), c.agent.clone()))
                    .collect::<Vec<_>>(),
                rig.core.sessions.watch_sessions().borrow().clone()
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports().len(), 1, "{:#?}", rig.prompts.lock().unwrap());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn report_false_and_the_setting_keep_the_parent_quiet() {
    let rig = rig();
    // What `create_chat { report: false }` sends before the first Run.
    let id = uuid::Uuid::new_v4().to_string();
    halterio_rpc::memory_client(rig.core.rpc_service())
        .call(
            halterio_rpc::methods::PARENT_WAKE,
            json!({ "op": "report", "chatId": id, "report": false }),
        )
        .await
        .unwrap();
    rig.core
        .workspace
        .create_chat_with_parent(
            &id,
            Some(PROJECT),
            None,
            Some(mock_config()),
            None,
            Some("parent".into()),
        )
        .unwrap();
    rig.core
        .doc_host
        .queue_command_with_transfers(
            &id,
            rig.run("hush"),
            Vec::new(),
            Some(halterio_proto::mesh::AgentOrigin {
                device_id: rig.core.device_id.clone(),
                chat_id: Some("parent".into()),
            }),
        )
        .unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports(), Vec::<String>::new());
    // The person turned reports off in Settings.
    let data = rig._dir.path().join("data");
    std::fs::write(
        data.join("ui-settings.json"),
        json!({ halterio_engine::parent_wake::SETTING: false }).to_string(),
    )
    .unwrap();
    rig.child("Also quiet", "shh").await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports(), Vec::<String>::new());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reported_result_reaches_the_parent_instead_of_the_last_reply() {
    let rig = rig();
    let child = rig
        .child("Notes", "report: Wrote notes.txt on halterio/notes.")
        .await;
    let reports = rig.wait_for_reports(1).await;
    let report = &reports[0];
    assert!(
        report.contains("Its result: done\nWrote notes.txt on halterio/notes.\nBranch: halterio/notes\nFiles: notes.txt"),
        "{report}"
    );
    assert!(!report.contains("Its last reply"), "{report}");
    // The child's doc holds it as a system entry, after the turn's reply.
    let entries = rig
        .core
        .doc_host
        .open(&child)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let found = halterio_doc::current_result(&entries).expect("a result entry");
    assert_eq!(found.summary, "Wrote notes.txt on halterio/notes.");
    let roles: Vec<_> = entries.iter().map(|e| e.role).collect();
    assert!(
        roles.contains(&halterio_doc::MessageRole::System),
        "{roles:?}"
    );
    // The parent's get_chat shows it too.
    let chat = rig
        .parent
        .call("get_chat", json!({ "chat": child }))
        .await
        .unwrap();
    assert_eq!(chat["result"]["status"], "done", "{chat}");
    assert_eq!(chat["result"]["artifacts"]["files"][0], "notes.txt");
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_level_chat_cannot_report_a_result() {
    let rig = rig();
    let client = halterio_rpc::memory_client(rig.core.rpc_service());
    let refused = client
        .call(
            halterio_rpc::methods::REPORT_SIDE_CHAT_RESULT,
            json!({ "chatId": "parent", "status": "done", "summary": "I did it all" }),
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("no parent"), "{refused}");
    let child = rig.child("Bad", "anything").await;
    let refused = client
        .call(
            halterio_rpc::methods::REPORT_SIDE_CHAT_RESULT,
            json!({ "chatId": child, "status": "maybe", "summary": "x" }),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("done, blocked or failed"),
        "{refused}"
    );
    for chat in ["parent", child.as_str()] {
        let entries = rig
            .core
            .doc_host
            .open(chat)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        assert!(halterio_doc::latest_result(&entries).is_none(), "{chat}");
    }
    rig.core.shutdown().await;
}
