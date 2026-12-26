//! A bug made from a template (H7, docs/design/hive.md §4), on its host:
//! the `setHiveBug` the New bug dialog sends keeps the template on the row,
//! and the bug's first run (or the first read of its home) writes the
//! template's lines into `RULES.md` and `CREW.md` and proposes its timer,
//! paused, as a change waiting for the person's approval. Once a bug.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::automations::{ActionKind, AutomationsSnapshot, Trigger};
use halterio_proto::hive::templates::{REPORT_FIRST, crew_file, find};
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
                text: "Hello.".into(),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_templated_bug_is_seeded_and_proposes_its_timer_paused_once() {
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
    let web_path = web.to_string_lossy().into_owned();
    let space = uuid::Uuid::new_v4().to_string();
    mutate(
        json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
        "path": web_path}),
    )
    .await
    .unwrap();
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let new_bug = |title: &'static str, join: serde_json::Value| {
        let (mutate, space, config) = (&mutate, space.clone(), config.clone());
        async move {
            let chat = uuid::Uuid::new_v4().to_string();
            mutate(json!({"op": "createChat", "chatId": chat, "spaceId": space, "config": config}))
                .await
                .unwrap();
            mutate(json!({"op": "renameChat", "chatId": chat, "title": title}))
                .await
                .unwrap();
            let mut join = join;
            join["op"] = "setHiveBug".into();
            join["chatId"] = chat.clone().into();
            join["species"] = "bee".into();
            mutate(join).await.unwrap();
            chat
        }
    };
    let ran = |count: usize| {
        let requests = requests.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while requests.lock().unwrap().len() < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the run started");
            // Let it settle before the next one in the same session.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let dispatch = |chat: &str, id: String| {
        let (core, chat, web_path) = (&core, chat.to_owned(), web_path.clone());
        async move {
            core.sessions
                .dispatch(
                    &chat,
                    HarnessId::Mock,
                    run("Hello there.", &web_path),
                    Some(id),
                )
                .await
                .unwrap();
        }
    };
    let pending = || async {
        let listed: AutomationsSnapshot = client
            .call_as(methods::LIST_AUTOMATIONS, json!({}))
            .await
            .unwrap();
        listed.pending
    };
    let home = |chat: &str| data.join("hive").join(chat);
    let read = |chat: &str, file: &str| std::fs::read_to_string(home(chat).join(file)).unwrap();

    // The dialog's New bug, from "Pull request review".
    let reviewer = new_bug(
        "Reviewer",
        json!({"template": "pull-request-review", "templateTz": "Europe/Zurich"}),
    )
    .await;
    assert_eq!(
        core.workspace.hive_template(&reviewer),
        Some(("pull-request-review".into(), Some("Europe/Zurich".into())))
    );
    assert!(
        pending().await.is_empty(),
        "nothing before its home is made"
    );
    dispatch(&reviewer, "u1".into()).await;
    ran(1).await;

    let t = find("pull-request-review").unwrap();
    let rules = read(&reviewer, "RULES.md");
    assert!(
        rules.starts_with(&format!("# Rules for Reviewer\n- {REPORT_FIRST}\n")),
        "{rules}"
    );
    assert!(rules.contains(t.rules[1]));
    assert_eq!(read(&reviewer, "CREW.md"), crew_file("Reviewer", t));
    let waiting = pending().await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let change = &waiting[0];
    assert_eq!(change.requested_by_chat.as_deref(), Some(reviewer.as_str()));
    assert!(
        change
            .note
            .as_deref()
            .unwrap()
            .contains("“Pull request review” template")
    );
    assert!(change.automation_id.is_none(), "a new automation");
    let timer = &change.proposed;
    assert!(!timer.enabled, "it arrives paused");
    assert_eq!(timer.name, "Reviewer: Pull requests to review");
    assert_eq!(timer.project_id, space);
    assert_eq!(timer.action.kind, ActionKind::MessageChat);
    assert_eq!(timer.action.chat.as_deref(), Some(reviewer.as_str()));
    assert_eq!(timer.action.harness, HarnessId::Mock);
    assert_eq!(timer.action.prompt, t.timers[0].prompt);
    match &timer.triggers[..] {
        [Trigger::Schedule(schedule)] => {
            assert_eq!(schedule.tz, "Europe/Zurich");
            assert_eq!(schedule.time.as_deref(), Some("10:00"));
        }
        other => panic!("{other:?}"),
    }
    // On the wire, as every client reads a pending change.
    let wire = serde_json::to_value(change).unwrap();
    assert_eq!(wire["proposed"]["action"]["kind"], "message_chat");
    assert_eq!(wire["proposed"]["enabled"], false);
    assert_eq!(wire["requestedByChat"], reviewer.as_str());

    // A second run, an Edit and a read of its home propose nothing more,
    // and the Edit keeps the template.
    dispatch(&reviewer, "u2".into()).await;
    ran(2).await;
    mutate(json!({"op": "setHiveBug", "chatId": reviewer, "species": "moth"}))
        .await
        .unwrap();
    mutate(
        json!({"op": "setHiveBug", "chatId": reviewer, "species": "moth",
        "template": "ci-failures"}),
    )
    .await
    .unwrap();
    assert_eq!(
        core.workspace
            .hive_template(&reviewer)
            .map(|(id, _)| id)
            .as_deref(),
        Some("pull-request-review"),
        "written once"
    );
    let _: halterio_proto::hive::HomeFiles = client
        .call_as(methods::HIVE_FILES, json!({ "chatId": reviewer }))
        .await
        .unwrap();
    assert_eq!(pending().await.len(), 1);

    // A newer app's template, and none: plain homes, nothing proposed.
    let newer = new_bug("Newer", json!({"template": "nope", "templateTz": "UTC"})).await;
    let plain = new_bug("Plain", json!({})).await;
    dispatch(&newer, "u3".into()).await;
    ran(3).await;
    dispatch(&plain, "u4".into()).await;
    ran(4).await;
    assert_eq!(read(&newer, "RULES.md"), "# Rules for Newer\n");
    assert_eq!(read(&plain, "RULES.md"), "# Rules for Plain\n");
    assert_eq!(core.workspace.hive_template(&plain), None);
    assert_eq!(pending().await.len(), 1);

    // The Overview read the home before any run: that read seeds it, and a
    // bug without a time zone gets UTC. Its run proposes nothing more.
    let mornings = new_bug("Mornings", json!({"template": "morning-summary"})).await;
    let listed: halterio_proto::hive::HomeFiles = client
        .call_as(methods::HIVE_FILES, json!({ "chatId": mornings }))
        .await
        .unwrap();
    let names: Vec<&str> = listed.files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(
        names,
        ["DIGEST.md", "RULES.md", "CREW.md", "NOTES.md"],
        "the marker isn't listed"
    );
    let waiting = pending().await;
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    let morning = waiting
        .iter()
        .find(|change| change.requested_by_chat.as_deref() == Some(mornings.as_str()))
        .unwrap();
    match &morning.proposed.triggers[..] {
        [Trigger::Schedule(schedule)] => assert_eq!(schedule.tz, "UTC"),
        other => panic!("{other:?}"),
    }
    dispatch(&mornings, "u5".into()).await;
    ran(5).await;
    assert_eq!(pending().await.len(), 2);

    // A host that ran the kickoff before the row's template reached it: the
    // plain home is seeded on the next run, the rules the lead saved kept.
    let late = new_bug("Late", json!({})).await;
    dispatch(&late, "u6".into()).await;
    ran(6).await;
    std::fs::write(
        home(&late).join("RULES.md"),
        "# Rules for Late\n- Only main.\n",
    )
    .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": late, "species": "bee",
        "template": "ci-failures", "templateTz": "Not/AZone"}))
    .await
    .unwrap();
    dispatch(&late, "u7".into()).await;
    ran(7).await;
    assert_eq!(read(&late, "RULES.md"), "# Rules for Late\n- Only main.\n");
    assert!(read(&late, "CREW.md").contains("Reproduce the failure"));
    let waiting = pending().await;
    assert_eq!(waiting.len(), 3, "{waiting:?}");
    let ci = waiting
        .iter()
        .find(|change| change.requested_by_chat.as_deref() == Some(late.as_str()))
        .unwrap();
    match &ci.proposed.triggers[..] {
        [Trigger::Schedule(schedule)] => {
            assert_eq!(schedule.tz, "UTC", "a zone that doesn't parse is UTC")
        }
        other => panic!("{other:?}"),
    }

    // A bug in Recently deleted may come back: its timer keeps waiting. Gone
    // for good, it no longer does (it couldn't be approved, and it would
    // count toward the 20 that may wait).
    mutate(json!({"op": "trashChat", "chatId": mornings}))
        .await
        .unwrap();
    assert_eq!(pending().await.len(), 3);
    mutate(json!({"op": "purgeChat", "chatId": mornings}))
        .await
        .unwrap();
    let waiting = pending().await;
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(
        waiting
            .iter()
            .all(|change| change.requested_by_chat.as_deref() != Some(mornings.as_str()))
    );

    // Nothing was turned on, and nothing ran on its own.
    let listed: AutomationsSnapshot = client
        .call_as(methods::LIST_AUTOMATIONS, json!({}))
        .await
        .unwrap();
    assert!(listed.automations.is_empty(), "proposals only: {listed:?}");
    assert_eq!(requests.lock().unwrap().len(), 7);
}
