//! Pausing a bug (docs/design/hive.md §5, H11) in a real engine: its crew
//! keeps working and its report is saved, but the bug takes no turn until the
//! person resumes it; then everything held arrives as one message, with the
//! lead's line for it, once.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_doc::SessionCommandPayload;
use halterio_engine::hive_pause::{RESUME_HEADER, is_resume};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::methods;
use serde_json::json;

const PROJECT: &str = "space-pause";
const BUG: &str = "bug";

/// Answers every prompt at once and records it.
struct Echo(Arc<Mutex<Vec<String>>>);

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
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: format!("done with: {first}"),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            }),
        ])
        .boxed())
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
    rpc: halterio_rpc::RpcClient,
    data: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Echo(prompts.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    // Runs carry the Halterio MCP server's env only when a port is served;
    // nothing dials it here.
    core.sessions.set_ipc_port(27697);
    // A bug's home is beside the token file: the lead's line needs it.
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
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
        .create_chat(BUG, Some(PROJECT), None, None, None)
        .unwrap();
    core.workspace.rename_chat(BUG, "Checkout").unwrap();
    core.workspace.set_chat_config(BUG, &mock_config()).unwrap();
    let rpc = halterio_rpc::memory_client(core.rpc_service());
    Rig {
        core,
        prompts,
        rpc,
        data,
        _dir: dir,
    }
}

impl Rig {
    async fn mutate(&self, params: serde_json::Value) -> Result<serde_json::Value, String> {
        self.rpc
            .call(methods::MUTATE, params)
            .await
            .map_err(|error| error.to_string())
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

    /// A crew session the bug's agent started and drove, as `create_chats`
    /// does.
    fn crew(&self, title: &str, prompt: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.core
            .workspace
            .create_chat_with_parent(
                &id,
                Some(PROJECT),
                None,
                Some(mock_config()),
                None,
                Some(BUG.into()),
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
                    chat_id: Some(BUG.into()),
                }),
            )
            .unwrap();
        id
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    /// What reached the bug's agent: reports and resume messages.
    fn to_the_bug(&self) -> Vec<String> {
        self.prompts()
            .into_iter()
            .filter(|p| p.starts_with("[Report") || is_resume(p))
            .collect()
    }

    fn held(&self) -> u32 {
        halterio_proto::hive::bug(&self.core.workspace.hive_bugs(), BUG).map_or(0, |bug| bug.held)
    }

    async fn wait_for(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}; prompts {:#?}",
                self.prompts()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_bug_s_crew_report_waits_and_arrives_once_on_resume() {
    let rig = rig();
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "bee"}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": true}))
        .await
        .unwrap();
    assert!(rig.core.workspace.hive_bugs()[0].paused);
    // Its home, as its first turn as a lead made it.
    halterio_engine::hive::ensure_home(&rig.data.join("hive").join(BUG), "Checkout").unwrap();

    // The crew keeps working; its report is saved, and held.
    let crew = rig.crew("Fix the totals", "fix the totals");
    rig.wait_for("the crew's turn", |rig| {
        rig.prompts()
            .iter()
            .any(|p| p.starts_with("fix the totals"))
    })
    .await;
    rig.wait_for("the row to say one waits", |rig| rig.held() == 1)
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(rig.to_the_bug().is_empty(), "no turn while paused");
    let reports = rig.data.join("hive").join(BUG).join("reports");
    let saved: Vec<_> = std::fs::read_dir(&reports)
        .expect("the report was saved")
        .collect();
    assert_eq!(saved.len(), 1, "{reports:?}");

    // Only a bug pauses.
    for chat in [crew.as_str(), "nobody"] {
        let refused = rig
            .mutate(json!({"op": "setHivePaused", "chatId": chat, "paused": true}))
            .await;
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("isn’t in the Hive")),
            "{chat}: {refused:?}"
        );
    }

    // Resumed: one message with what waited, read as such, and the count
    // goes back to nothing.
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": false}))
        .await
        .unwrap();
    rig.wait_for("the resume message", |rig| !rig.to_the_bug().is_empty())
        .await;
    rig.wait_for("the count to clear", |rig| rig.held() == 0)
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let sent = rig.to_the_bug();
    assert_eq!(sent.len(), 1, "{sent:#?}");
    let message = &sent[0];
    assert!(message.starts_with(RESUME_HEADER), "{message}");
    assert!(
        message.contains("While Checkout was paused, 1 thing came in"),
        "{message}"
    );
    assert!(
        message.contains(&format!("chat {crew}, finished its turn")),
        "{message}"
    );
    assert!(message.contains("done with: fix the totals"), "{message}");
    assert!(
        message.contains("The person paused you and has resumed you"),
        "the lead's line: {message}"
    );
    rig.core.shutdown().await;
}

/// A message the person scheduled for next week (IM14) doesn't hold the
/// resume message back: only a row whose time has come counts as queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_scheduled_for_later_doesn_t_hold_the_resume_message() {
    let rig = rig();
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "bee"}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": true}))
        .await
        .unwrap();
    halterio_engine::hive::ensure_home(&rig.data.join("hive").join(BUG), "Checkout").unwrap();
    let week = chrono::Utc::now().timestamp_millis() + 7 * 24 * 3600 * 1000;
    rig.core
        .doc_host
        .queue_message_at(BUG, "next week", Vec::new(), true, Some(week))
        .unwrap();
    rig.crew("Fix the totals", "fix the totals");
    rig.wait_for("the row to say one waits", |rig| rig.held() == 1)
        .await;
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": false}))
        .await
        .unwrap();
    rig.wait_for("the resume message", |rig| !rig.to_the_bug().is_empty())
        .await;
    assert!(
        !rig.prompts().iter().any(|p| p.starts_with("next week")),
        "the scheduled message still waits for its time"
    );
    rig.core.shutdown().await;
}

/// Held, then the engine stops before the person resumes the bug: what
/// waited is still there after the restart and goes once.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_paused_bug_holds_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let start = || {
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Echo(prompts.clone())));
        let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
        core.sessions.set_ipc_port(27697);
        core.sessions
            .set_ipc_token_file(data.join("ipc-token-agent"));
        let rpc = halterio_rpc::memory_client(core.rpc_service());
        Rig {
            core,
            prompts,
            rpc,
            data: data.clone(),
            _dir: tempfile::tempdir().unwrap(),
        }
    };
    let rig = start();
    rig.core
        .workspace
        .create_space(
            PROJECT,
            &rig.core.device_id,
            work.to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    rig.core
        .workspace
        .create_chat(BUG, Some(PROJECT), None, None, None)
        .unwrap();
    rig.core.workspace.rename_chat(BUG, "Checkout").unwrap();
    rig.core
        .workspace
        .set_chat_config(BUG, &mock_config())
        .unwrap();
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "bee"}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": true}))
        .await
        .unwrap();
    let crew = rig.crew("Fix the totals", "fix the totals");
    rig.wait_for("the row to say one waits", |rig| rig.held() == 1)
        .await;
    rig.core.shutdown().await;
    drop(rig);

    let rig = start();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(rig.to_the_bug().is_empty(), "still paused, still held");
    assert_eq!(rig.held(), 1);
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": false}))
        .await
        .unwrap();
    rig.wait_for("the resume message", |rig| !rig.to_the_bug().is_empty())
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let sent = rig.to_the_bug();
    assert_eq!(sent.len(), 1, "{sent:#?}");
    assert!(sent[0].contains(&format!("chat {crew}, finished its turn")));
    rig.core.shutdown().await;
}

/// A bug whose session is on another computer of this account, one still
/// on an engine from before pause and upkeep: that computer reads the row
/// from this registry and would ignore `paused` and `tidyNotes`, so turning
/// either on is refused ("needs an update") and the row stays as it was.
/// Once its device row says it runs this release, both go through; turning
/// a switch off is never refused.
#[tokio::test(flavor = "multi_thread")]
async fn pausing_a_bug_on_an_older_computer_of_the_account_is_refused() {
    let rig = rig();
    let studio = |capabilities: Vec<String>| halterio_proto::Device {
        id: "studio".into(),
        name: "Studio".into(),
        platform: "macos".into(),
        last_seen_at: None,
        created_at: None,
        version: Some("0.8.0".into()),
        cursor_sdk_version: None,
        capabilities,
    };
    rig.core
        .workspace
        .upsert_device_row(&studio(vec![halterio_proto::capabilities::HIVE_V1.into()]));
    rig.core
        .workspace
        .create_space("space-studio", "studio", "/Users/someone/work", None, false)
        .unwrap();
    rig.core
        .workspace
        .create_chat("on-studio", Some("space-studio"), None, None, None)
        .unwrap();
    rig.mutate(json!({"op": "setHiveBug", "chatId": "on-studio", "species": "moth"}))
        .await
        .unwrap();
    let row = |rig: &Rig| {
        halterio_proto::hive::bug(&rig.core.workspace.hive_bugs(), "on-studio")
            .cloned()
            .expect("its row")
    };

    for op in [
        json!({"op": "setHivePaused", "chatId": "on-studio", "paused": true}),
        json!({"op": "setHiveTidyNotes", "chatId": "on-studio", "on": true}),
    ] {
        let refused = rig.mutate(op.clone()).await;
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("host does not support")),
            "{op}: {refused:?}"
        );
    }
    assert!(!row(&rig).paused && !row(&rig).tidy_notes);
    // Off is always taken.
    rig.mutate(json!({"op": "setHivePaused", "chatId": "on-studio", "paused": false}))
        .await
        .unwrap();
    // A bug on this computer pauses as before.
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "bee"}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": true}))
        .await
        .unwrap();

    // Studio updated: its row advertises this release.
    rig.core
        .workspace
        .upsert_device_row(&studio(halterio_proto::capabilities::current()));
    rig.mutate(json!({"op": "setHivePaused", "chatId": "on-studio", "paused": true}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHiveTidyNotes", "chatId": "on-studio", "on": true}))
        .await
        .unwrap();
    assert!(row(&rig).paused && row(&rig).tidy_notes);
    rig.core.shutdown().await;
}


/// A bug's host with a registry of its own that missed the leave (it was
/// away) hears the join again as one (`rejoin`, sent by the account's
/// engine): the bug starts unpaused, untidied and with no purpose. An Edit
/// keeps them.
#[tokio::test(flavor = "multi_thread")]
async fn a_join_after_a_missed_leave_starts_the_bug_anew_on_its_host() {
    let rig = rig();
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "bee",
        "purpose": "Keep checkout green"}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHivePaused", "chatId": BUG, "paused": true}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHiveTidyNotes", "chatId": BUG, "on": true}))
        .await
        .unwrap();
    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "moth"}))
        .await
        .unwrap();
    let bug = rig.core.workspace.hive_bugs().remove(0);
    assert!(bug.paused && bug.tidy_notes, "an Edit keeps the switches");
    assert_eq!(bug.purpose.as_deref(), Some("Keep checkout green"));

    rig.mutate(json!({"op": "setHiveBug", "chatId": BUG, "species": "ant", "rejoin": true}))
        .await
        .unwrap();
    let bug = rig.core.workspace.hive_bugs().remove(0);
    assert_eq!(bug.species, halterio_proto::hive::Species::Ant);
    assert!(!bug.paused, "it runs");
    assert!(!bug.tidy_notes, "it doesn't tidy");
    assert_eq!(bug.purpose, None);
    rig.core.shutdown().await;
}
