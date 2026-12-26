//! A timer the automation editor makes for a bug (H8, docs/design/hive.md
//! §6, "Schedule"): the draft `halterio_proto::hive_schedule` gives the
//! editor saves as it is on the bug's engine, lists as the bug's timer, runs
//! as a message in the bug's own session, and switches off and on over the
//! same calls the Overview's switch sends.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::automations::{Automation, AutomationsSnapshot, Trigger};
use halterio_proto::hive_schedule::{message_chat_draft, state_line, timers};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::methods;

struct Capture(Arc<Mutex<Vec<RunRequest>>>);

#[async_trait]
impl Harness for Capture {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Capture"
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
        self.0.lock().unwrap().push(request);
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: "Nothing is stuck.".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("provider-session".into()),
            }),
        ])
        .boxed())
    }
}

async fn wait_for(requests: &Arc<Mutex<Vec<RunRequest>>>, count: usize) -> RunRequest {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(request) = requests.lock().unwrap().get(count - 1) {
                return request.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the bug's run started")
}

/// What the person sees as typed in `chat`'s transcript.
fn typed(core: &EngineCore, chat: &str) -> Vec<String> {
    core.doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap()
        .iter()
        .filter(|entry| entry.role == MessageRole::User)
        .flat_map(|entry| entry.parts.iter())
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_editors_timer_for_a_bug_saves_lists_runs_and_switches() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Capture(requests.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27699);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let web = dir.path().join("web");
    std::fs::create_dir_all(&web).unwrap();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(
        json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
        "path": web.to_string_lossy()}),
    )
    .await
    .unwrap();
    // The bug's own agent and sandbox, which its timer's turns keep.
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let (bug, other) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    for chat in [&bug, &other] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "bee"}))
        .await
        .unwrap();

    // What "Add…" opens, as the editor sends it on Save: a name, a prompt
    // and the "Run now" trigger every saved automation carries. Its harness
    // is the field the draft must fill, not the agent the turn runs on.
    let mut draft = message_chat_draft(&bug, &space, HarnessId::ClaudeCode, "UTC");
    draft.name = "Morning check".into();
    draft.action.prompt = "Look over the crew and tell me what’s stuck.".into();
    draft.triggers.push(Trigger::Manual);
    let saved: Automation = client
        .call_as(
            methods::SAVE_AUTOMATION,
            json!({ "automation": draft, "confirmFullAccess": false }),
        )
        .await
        .expect("the editor's draft saves as it is");
    assert!(!saved.id.is_empty());

    // A timer of another session in the same project isn't the bug's.
    let mut nightly = message_chat_draft(&other, &space, HarnessId::Mock, "UTC");
    nightly.name = "The other session".into();
    nightly.action.prompt = "Hello".into();
    client
        .call_as::<Automation>(
            methods::SAVE_AUTOMATION,
            json!({ "automation": nightly, "confirmFullAccess": false }),
        )
        .await
        .unwrap();

    let listed: AutomationsSnapshot = client
        .call_as(methods::LIST_AUTOMATIONS, json!({}))
        .await
        .unwrap();
    let mine = timers(&listed, &bug);
    assert_eq!(mine.len(), 1, "{listed:?}");
    assert_eq!(mine[0].automation.id, saved.id);
    assert!(mine[0].next_run_at.is_some(), "weekdays at 09:00 is scheduled");
    assert!(state_line(mine[0], Some("soon")).text.starts_with("Next soon"));

    // "Run now" (the editor's Test) messages the bug in its own session.
    client
        .call(methods::RUN_AUTOMATION, json!({ "id": saved.id, "source": "Test" }))
        .await
        .unwrap();
    let run = wait_for(&requests, 1).await;
    assert!(
        run.prompt.contains("Look over the crew and tell me what’s stuck."),
        "{}",
        run.prompt
    );
    assert!(
        run.prompt
            .contains("An automation the person set up sent this message, not the person"),
        "the lead's line for an automation: {}",
        run.prompt
    );
    assert_eq!(run.harness, Some(HarnessId::Mock));
    assert_eq!(run.model.as_deref(), Some("mock-1"));
    assert_eq!(run.sandbox, SandboxLevel::WorkspaceWrite);
    assert!(run.auto_approve, "its turns are approved, as an agent-made timer's are");
    assert_eq!(run.cwd, web.to_string_lossy());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        typed(&core, &bug)
            .iter()
            .any(|text| text.contains("Look over the crew")),
        "the bug's transcript keeps the timer's message"
    );
    assert!(typed(&core, &other).is_empty());
    assert!(!core.workspace.chat(&bug).unwrap().unwrap().archived);

    // The Overview's switch: off, then on again.
    client
        .call(
            methods::SET_AUTOMATION_ENABLED,
            json!({ "id": saved.id, "enabled": false }),
        )
        .await
        .unwrap();
    let listed: AutomationsSnapshot = client
        .call_as(methods::LIST_AUTOMATIONS, json!({}))
        .await
        .unwrap();
    let off = timers(&listed, &bug);
    assert!(!off[0].automation.enabled);
    assert_eq!(state_line(off[0], None).text, "Off");
    client
        .call(
            methods::SET_AUTOMATION_ENABLED,
            json!({ "id": saved.id, "enabled": true }),
        )
        .await
        .unwrap();
    let listed: AutomationsSnapshot = client
        .call_as(methods::LIST_AUTOMATIONS, json!({}))
        .await
        .unwrap();
    assert!(timers(&listed, &bug)[0].automation.enabled);
}
