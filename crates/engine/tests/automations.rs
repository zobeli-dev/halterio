//! Automations end to end on a real engine core: "Run now" over RPC creates a
//! chat in a fresh worktree, the harness turn runs through the durable
//! command ledger, and the run record settles from the session status
//! (docs/design/automations.md §10).

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::automations::{AutomationRun, AutomationsSnapshot, Outcome, RunStatus};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use halterio_rpc::methods;

struct RecordingHarness {
    requests: Arc<Mutex<Vec<RunRequest>>>,
}

#[async_trait]
impl Harness for RecordingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Recorder"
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
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.requests.lock().unwrap().push(request.clone());
        let events: Vec<Result<AgentEvent, HarnessError>> = vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "sess-aut".into(),
                assistant_message_id: "a-1".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "Checked: nothing to do.".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("sess-aut".into()),
            }),
        ];
        Ok(futures::stream::iter(events).boxed())
    }
}

fn git(cwd: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn run_now_starts_a_worktree_chat_and_settles() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp_path = tmp.path().canonicalize().unwrap();
    let repo = tmp_path.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);

    let requests = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(RecordingHarness {
        requests: requests.clone(),
    }));
    let core = EngineCore::assemble(
        &tmp_path.join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    core.workspace
        .create_space(
            "space-aut",
            &core.device_id,
            &repo.to_string_lossy(),
            Some("Repo".into()),
            true,
        )
        .expect("create project");
    core.automations.start();
    let client = halterio_rpc::memory_client(core.rpc_service());
    client
        .call(
            methods::SET_WORKTREE_SETTINGS,
            serde_json::json!({ "useCustomDirectory": true, "customDirectory": tmp_path.join("worktrees") }),
        )
        .await
        .expect("worktree directory");

    let saved = client
        .call(
            methods::SAVE_AUTOMATION,
            serde_json::json!({ "automation": {
                "name": "Audit",
                "projectId": "space-aut",
                "triggers": [{ "kind": "manual" }],
                "action": { "harness": "mock", "prompt": "Audit {{project.name}}" }
            }}),
        )
        .await
        .expect("save");
    let id = saved["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("aut_"));

    let reply = client
        .call(
            methods::RUN_AUTOMATION,
            serde_json::json!({ "id": id, "source": "CLI" }),
        )
        .await
        .expect("run now");
    let runs: Vec<AutomationRun> = serde_json::from_value(reply["runs"].clone()).unwrap();
    assert_eq!(runs.len(), 1);
    let chat_id = runs[0].chat_id.clone().expect("a chat");

    // The run settles from the session status.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let run = loop {
        let reply = client
            .call(
                methods::LIST_AUTOMATION_RUNS,
                serde_json::json!({ "id": id }),
            )
            .await
            .unwrap();
        let runs: Vec<AutomationRun> = serde_json::from_value(reply["runs"].clone()).unwrap();
        if runs[0].status.is_finished() {
            break runs[0].clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run never settled: {:?}",
            runs[0]
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(run.status, RunStatus::Settled, "{run:?}");
    // It never called report_result, so it waits in the inbox.
    assert_eq!(run.outcome, Some(Outcome::Unknown));
    assert!(
        run.branch
            .as_deref()
            .is_some_and(|b| b.starts_with("halterio/")),
        "{run:?}"
    );

    let request = requests.lock().unwrap()[0].clone();
    assert!(request.prompt.contains("Audit Repo"));
    assert!(request.prompt.starts_with("[Halterio automation \"Audit\""));
    assert_ne!(
        request.cwd,
        repo.to_string_lossy(),
        "the run worked in a worktree"
    );
    assert!(request.auto_approve, "the worktree profile auto-approves");

    let chat = core
        .workspace
        .chat(&chat_id)
        .unwrap()
        .expect("the chat exists");
    assert_eq!(chat.title.as_deref(), Some("Audit: CLI"));
    assert_eq!(chat.space_id.as_deref(), Some("space-aut"));

    let snapshot: AutomationsSnapshot = serde_json::from_value(
        client
            .call(methods::LIST_AUTOMATIONS, serde_json::json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(snapshot.chats.get(&chat_id), Some(&id));
    assert!(snapshot.inbox.iter().any(|r| r.id == run.id));
    core.automations.stop();
}
