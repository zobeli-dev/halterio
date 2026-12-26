//! A bug's rules edited by hand (`WriteHiveFile`, docs/design/hive.md §6)
//! in a real engine: the edit is written when the file still reads what the
//! person opened and refused when the lead wrote meanwhile; only the two rule
//! files of a bug on this host can be written; it travels over the account
//! relay; and the lead's next turn, only that one, is told to read them
//! again.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::hive::{
    EDIT_CONFLICT, EDIT_NOT_A_BUG, EDIT_NOT_EDITABLE, HomeFile, HomeFileContent,
};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::{RpcError, methods};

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
                text: "On it.".into(),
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

fn run(prompt: &str, cwd: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(HarnessId::Mock),
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        resume: None,
        attachments: vec![],
        worktree: None,
        env: Default::default(),
    }
}

fn failed(error: RpcError) -> String {
    match error {
        RpcError::Failed(message) => message,
        other => panic!("not a refusal: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_edits_a_bugs_rules_and_the_lead_hears_of_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Capture(requests.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27698);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let relay = halterio_rpc::memory_client(core.relay_service());
    let mutate = |params: serde_json::Value| client.call(methods::MUTATE, params);

    let cwd = dir.path().join("web");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy().into_owned();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
        "path": cwd}))
    .await
    .unwrap();
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let (bug, plain) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    for chat in [&bug, &plain] {
        mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
            .await
            .unwrap();
    }
    mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "ant"}))
        .await
        .unwrap();
    let home = data.join("hive").join(&bug);

    let read = |file: &'static str| {
        let (client, bug) = (&client, bug.clone());
        async move {
            client
                .call_as::<HomeFileContent>(
                    methods::HIVE_FILES,
                    json!({ "chatId": bug, "file": file }),
                )
                .await
                .unwrap()
                .content
        }
    };

    // What the Overview opened, then saved.
    let opened = read("RULES.md").await;
    assert_eq!(opened, "# Rules for Checkout\n");
    let edited = "# Rules for Checkout\n- Never push to main.\n- Open pull requests as drafts.";
    let entry: HomeFile = client
        .call_as(
            methods::WRITE_HIVE_FILE,
            json!({"chatId": bug, "file": "RULES.md", "content": edited, "base": opened}),
        )
        .await
        .unwrap();
    let saved = format!("{edited}\n");
    assert_eq!(entry.name, "RULES.md");
    assert_eq!(entry.bytes, saved.len() as u64);
    assert_eq!(read("RULES.md").await, saved);

    // A second edit from the text first opened: the file moved on, so
    // nothing is written.
    let error = client
        .call(
            methods::WRITE_HIVE_FILE,
            json!({"chatId": bug, "file": "RULES.md", "content": "- Mine", "base": opened}),
        )
        .await
        .unwrap_err();
    assert_eq!(failed(error), EDIT_CONFLICT);
    assert_eq!(read("RULES.md").await, saved);

    // Only the two rule files, and only a bug's.
    for (chat, file, sentence) in [
        (&bug, "NOTES.md", EDIT_NOT_EDITABLE),
        (&bug, "../ipc-token-agent", EDIT_NOT_EDITABLE),
        (&bug, "reports/a.md", EDIT_NOT_EDITABLE),
        (&plain, "RULES.md", EDIT_NOT_A_BUG),
    ] {
        let error = client
            .call(
                methods::WRITE_HIVE_FILE,
                json!({"chatId": chat, "file": file, "content": "x", "base": ""}),
            )
            .await
            .unwrap_err();
        assert_eq!(failed(error), sentence, "{file}");
    }
    assert!(!data.join("hive").join(&plain).exists(), "no home for a session that isn't a bug");
    assert!(!home.join("reports").join("a.md").exists());

    // The account relay carries it (the web app edits there): the rules are
    // no secret, and the relay already carries messages to the bug.
    let crew_opened = read("CREW.md").await;
    let _: HomeFile = relay
        .call_as(
            methods::WRITE_HIVE_FILE,
            json!({"chatId": bug, "file": "CREW.md", "content": "# Crew\n- Run the tests first.\n",
            "base": crew_opened}),
        )
        .await
        .expect("the relay carries a rules edit");
    assert_eq!(read("CREW.md").await, "# Crew\n- Run the tests first.\n");

    // The lead's next turn is told, once; the transcript keeps the message.
    let dispatch = |prompt: &'static str, id: &'static str| {
        let (core, bug, cwd) = (&core, bug.clone(), cwd.clone());
        async move {
            core.sessions
                .dispatch(&bug, HarnessId::Mock, run(prompt, &cwd), Some(id.into()))
                .await
                .unwrap();
        }
    };
    let wait_for = |count: usize| {
        let requests = requests.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while requests.lock().unwrap().len() < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the run started");
        }
    };
    dispatch("What's next?", "u1").await;
    wait_for(1).await;
    let first = requests.lock().unwrap()[0].prompt.clone();
    assert!(first.starts_with("What's next?\n\n[Halterio: you are Checkout"), "{first}");
    assert!(
        first.ends_with(
            "\n\n[Halterio: the person edited RULES.md and CREW.md by hand since your last turn. \
             Read them again with the Halterio hive_file tool and follow them from now on. \
             Nobody typed this line.]"
        ),
        "{first}"
    );
    assert!(!home.join(".edited.json").exists());
    tokio::time::sleep(Duration::from_millis(200)).await;

    // An edit before a harness command waits for the next real turn.
    let rules_now = read("RULES.md").await;
    let _: HomeFile = client
        .call_as(
            methods::WRITE_HIVE_FILE,
            json!({"chatId": bug, "file": "RULES.md", "content": "- Only drafts.", "base": rules_now}),
        )
        .await
        .unwrap();
    dispatch("/compact", "u2").await;
    wait_for(2).await;
    assert_eq!(requests.lock().unwrap()[1].prompt, "/compact");
    assert!(home.join(".edited.json").exists(), "kept for the next turn");
    tokio::time::sleep(Duration::from_millis(200)).await;

    dispatch("And then?", "u3").await;
    wait_for(3).await;
    let third = requests.lock().unwrap()[2].prompt.clone();
    assert!(
        third.ends_with("[Halterio: the person edited RULES.md by hand since your last turn. Read it again with the Halterio hive_file tool and follow it from now on. Nobody typed this line.]"),
        "{third}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    dispatch("Anything else?", "u4").await;
    wait_for(4).await;
    let fourth = requests.lock().unwrap()[3].prompt.clone();
    assert!(fourth.starts_with("Anything else?\n\n[Halterio: you are Checkout"), "{fourth}");
    assert!(!fourth.contains("by hand"), "said once: {fourth}");

    // A bug that lives on another computer: this engine refuses rather
    // than write into a home of its own that the real lead never reads.
    mutate(json!({"op": "setChatHost", "chatId": bug, "deviceId": "device-b"}))
        .await
        .unwrap();
    let rules_now = std::fs::read_to_string(home.join("RULES.md")).unwrap();
    let error = client
        .call(
            methods::WRITE_HIVE_FILE,
            json!({"chatId": bug, "file": "RULES.md", "content": "- Elsewhere", "base": rules_now}),
        )
        .await
        .unwrap_err();
    assert_eq!(failed(error), EDIT_NOT_A_BUG);
    assert_eq!(std::fs::read_to_string(home.join("RULES.md")).unwrap(), rules_now);
    assert!(!home.join(".edited.json").exists());
}
