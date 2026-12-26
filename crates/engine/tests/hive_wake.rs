//! A bug woken in a real engine (docs/design/hive.md, H4): pull request news
//! about its crew reaches its agent as a turn, with the lead's line for news,
//! and the transcript keeps the news without it; an automation messaging a
//! bug on a schedule keeps everything a bug has (its line, its home, its row).
//! The watcher is fed fake pull request reads here; the sweep that reads
//! GitHub is driven with a scripted `gh` in `hive_wake_tests.rs`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::auto_fix_ci::PullRequestCi;
use halterio_engine::hive_wake::{DocHostMail, HiveWake, NEWS_HEADER, Timing};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::session_pull_requests::PullRequestLinkSource;
use halterio_proto::{
    AgentEvent, ChangeRequestState, ChangeRequestSummary, DoneStatus, HarnessId, Model,
    ReasoningLevel, RunRequest, SteeringMode,
};
use halterio_rpc::methods;

const URL: &str = "https://github.com/acme/app/pull/12";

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
                text: "Noted.".into(),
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

fn ci(head: char, checks: serde_json::Value) -> PullRequestCi {
    PullRequestCi {
        head: head.to_string().repeat(40),
        checks: serde_json::from_value(checks).unwrap(),
        review_decision: String::new(),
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
async fn a_bug_is_woken_by_its_crew_s_pull_request_and_by_a_schedule() {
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
    let config = json!({"harness": "mock", "model": "mock-1", "reasoning": null,
        "sandbox": "workspace-write"});
    let (bug, crew) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    mutate(json!({"op": "createChat", "chatId": bug, "spaceId": space, "config": config}))
        .await
        .unwrap();
    mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "bee"}))
        .await
        .unwrap();
    mutate(
        json!({"op": "createChat", "chatId": crew, "spaceId": space, "config": config,
        "parentChatId": bug}),
    )
    .await
    .unwrap();
    mutate(json!({"op": "renameChat", "chatId": crew, "title": "Totals"}))
        .await
        .unwrap();
    core.workspace
        .link_pull_request(&crew, URL, PullRequestLinkSource::Created)
        .unwrap();
    core.workspace
        .set_pull_request_summary(
            &crew,
            URL,
            &ChangeRequestSummary {
                provider: "github".into(),
                number: 12,
                title: "Fix the totals".into(),
                url: URL.into(),
                state: ChangeRequestState::Open,
                base_ref: "main".into(),
                head_ref: "halterio/totals".into(),
            },
        )
        .unwrap();

    // The switch is on by default, and the person can turn it off and on.
    let published = core.workspace.watch_sidebar_preferences();
    assert!(published.borrow().hive[0].pull_request_news);
    mutate(json!({"op": "setHivePullRequestNews", "chatId": bug, "on": false}))
        .await
        .unwrap();
    assert!(!core.workspace.hive_bugs()[0].pull_request_news);
    mutate(json!({"op": "setHivePullRequestNews", "chatId": bug, "on": true}))
        .await
        .unwrap();
    assert!(
        mutate(json!({"op": "setHivePullRequestNews", "chatId": crew, "on": false}))
            .await
            .is_err(),
        "a crew session isn't a bug"
    );

    // The watcher, fed what a sweep would read, with no waiting.
    let hive = HiveWake::with_timing(
        core.workspace.clone(),
        Arc::new(DocHostMail::new(
            core.doc_host.clone(),
            core.workspace.clone(),
        )),
        &dir.path().join("wake"),
        Timing {
            debounce: Duration::ZERO,
            max_hold: Duration::ZERO,
            gap: Duration::ZERO,
        },
    );
    let review = || {
        let chats = core.workspace.read_chats().unwrap();
        let hosted: HashSet<&str> = chats
            .iter()
            .filter(|chat| chat.device_id == core.device_id && !chat.archived)
            .map(|chat| chat.id.as_str())
            .collect();
        hive.review(&chats, &hosted, &[], tokio::time::Instant::now());
    };
    hive.note_read(
        URL,
        &ci(
            'a',
            json!([{"__typename": "CheckRun", "name": "test", "status": "IN_PROGRESS"}]),
        ),
    );
    review();
    hive.note_read(
        URL,
        &ci(
            'a',
            json!([{"__typename": "CheckRun", "name": "test", "status": "COMPLETED",
                "conclusion": "FAILURE", "detailsUrl": "https://github.com/acme/app/actions/runs/7"}]),
        ),
    );
    review();

    let woken = wait_for(&requests, 1).await;
    assert!(woken.prompt.starts_with(NEWS_HEADER), "{}", woken.prompt);
    assert!(
        woken
            .prompt
            .contains("Its checks finished on aaaaaaa and 1 failed: test"),
        "{}",
        woken.prompt
    );
    assert!(woken.prompt.contains(&format!("chat {crew}")));
    // The lead's line for news, after it; the bug's own model and folder.
    assert!(
        woken
            .prompt
            .contains("[Halterio: you lead this crew as Checkout. Act on this pull request news"),
        "{}",
        woken.prompt
    );
    assert_eq!(woken.model.as_deref(), Some("mock-1"));
    assert_eq!(woken.cwd, web.to_string_lossy());
    let home = data.join("hive").join(&bug);
    assert_eq!(
        woken.mcp.as_ref().unwrap().env["HALTERIO_HIVE_HOME"],
        home.to_string_lossy()
    );
    let guide = std::fs::read_to_string(home.join("LEAD.md")).unwrap();
    assert!(
        guide.contains("News about your crew's pull requests"),
        "{guide}"
    );
    // The transcript keeps the news as it was sent, without the line.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let kept = typed(&core, &bug);
    assert_eq!(kept.len(), 1);
    assert!(kept[0].starts_with(NEWS_HEADER) && !kept[0].contains("Act on this pull request news"));

    // Told once.
    review();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(requests.lock().unwrap().len(), 1);

    // A timer: an automation that messages the bug every morning. "Run now"
    // starts a run the way its schedule does.
    let automation: halterio_proto::automations::Automation = serde_json::from_value(json!({
        "name": "Morning check",
        "projectId": space,
        "triggers": [
            {"kind": "schedule", "preset": "daily", "time": "09:00", "tz": "UTC"},
            {"kind": "manual"},
        ],
        "action": {"kind": "message_chat", "chat": bug, "harness": "mock",
            "prompt": "Look over the crew and tell me what is stuck."},
    }))
    .unwrap();
    let automation = core.automations.save(automation, false).unwrap();
    core.automations
        .run_now(&automation.id, None, "Run now")
        .await
        .unwrap();
    let scheduled = wait_for(&requests, 2).await;
    assert!(
        scheduled
            .prompt
            .starts_with("[Halterio automation \"Morning check\""),
        "{}",
        scheduled.prompt
    );
    assert!(
        scheduled
            .prompt
            .contains("Look over the crew and tell me what is stuck.")
    );
    assert!(
        scheduled
            .prompt
            .contains("An automation the person set up sent this message, not the person"),
        "{}",
        scheduled.prompt
    );
    assert!(
        scheduled
            .prompt
            .contains(&format!("{}/LEAD.md", home.to_string_lossy()))
    );
    let env = &scheduled.mcp.as_ref().unwrap().env;
    assert_eq!(env["HALTERIO_HIVE_HOME"], home.to_string_lossy());
    assert_eq!(env["HALTERIO_AUTOMATION_RUN"], "1");

    // It is still a bug in the Hive, its session open, its files where they were.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!core.workspace.chat(&bug).unwrap().unwrap().archived);
    assert_eq!(core.workspace.hive_bugs()[0].session_id, bug);
    let listed: halterio_proto::hive::HomeFiles = client
        .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
        .await
        .unwrap();
    assert!(listed.files.iter().any(|file| file.name == "RULES.md"));
    let kept = typed(&core, &bug);
    assert_eq!(kept.len(), 2);
    assert!(!kept[1].contains("An automation the person set up"));
}
