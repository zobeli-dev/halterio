//! Upkeep for a bug in a real engine (docs/design/hive.md, H14): its notes
//! are tidied at night in a turn of their own, on the agent's text-only path,
//! and the bug's session takes no turn; nothing runs for a bug that didn't
//! turn it on. A look-around timer is an ordinary automation messaging the
//! bug.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;

use halterio_doc::{MessagePart, MessageRole};
use halterio_engine::hive_upkeep::{
    HiveUpkeep, Outcome, SessionsTidyModel, TIDY_INSTRUCTIONS, TIDY_MIN_BYTES, Timing,
};
use halterio_engine::hive_wake::DocHostMail;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::hive::{HomeFileContent, HomeFiles, LOOK_AROUND_MARK, NOTES_PREV_FILE};
use halterio_proto::{AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode};
use halterio_rpc::methods;

#[derive(Default)]
struct Calls {
    runs: Vec<RunRequest>,
    texts: Vec<(String, String)>,
}

/// The bug's agent: a turn answers "Noted."; a text-only run answers the
/// notes it was sent, a fifth as long.
struct Scripted(Arc<Mutex<Calls>>);

fn reply(text: String) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    futures::stream::iter(vec![
        Ok(AgentEvent::TextDelta { text }),
        Ok(AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("provider-session".into()),
        }),
    ])
    .boxed()
}

fn shortened(prompt: &str) -> String {
    let notes = prompt
        .split_once("<notes>\n")
        .and_then(|(_, rest)| rest.rsplit_once("\n</notes>"))
        .map_or("", |(notes, _)| notes);
    notes
        .lines()
        .enumerate()
        .filter(|(n, line)| line.starts_with('#') || line.is_empty() || n % 5 == 0)
        .map(|(_, line)| format!("{line}\n"))
        .collect()
}

#[async_trait]
impl Harness for Scripted {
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
        self.0.lock().unwrap().runs.push(request);
        Ok(reply("Noted.".into()))
    }
    async fn run_text(
        &self,
        request: RunRequest,
        _: RunControls,
        instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let answer = shortened(&request.prompt);
        self.0
            .lock()
            .unwrap()
            .texts
            .push((instructions.to_owned(), request.prompt.clone()));
        Ok(reply(answer))
    }
}

fn notes() -> String {
    let mut notes = String::from("# Checkout: notes\n\n## Standing context\n\nThe new checkout.\n\n## Decisions\n\n");
    while (notes.len() as u64) < 14 * 1024 {
        let n = notes.len();
        notes.push_str(&format!("- 2026-11-18: decision {n}, from the person in the session.\n"));
    }
    notes
}

/// What the person sees as typed in `chat`'s transcript.
fn typed(core: &EngineCore, chat: &str) -> Vec<String> {
    let Ok(handle) = core.doc_host.open(chat) else {
        return Vec::new();
    };
    handle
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

fn at(day: u32, hour: u32) -> chrono::NaiveDateTime {
    chrono::NaiveDate::from_ymd_opt(2026, 11, day)
        .unwrap()
        .and_hms_opt(hour, 0, 0)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bug_s_notes_are_tidied_without_a_turn_and_a_look_around_is_a_timer() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let calls = Arc::new(Mutex::new(Calls::default()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Scripted(calls.clone())));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions.set_ipc_port(27696);
    core.sessions.set_ipc_token_file(data.join("ipc-token-agent"));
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
    let bug = uuid::Uuid::new_v4().to_string();
    mutate(json!({"op": "createChat", "chatId": bug, "spaceId": space, "config": config}))
        .await
        .unwrap();
    mutate(json!({"op": "renameChat", "chatId": bug, "title": "Checkout"}))
        .await
        .unwrap();
    mutate(json!({"op": "setHiveBug", "chatId": bug, "species": "bee"}))
        .await
        .unwrap();
    // Its home, as its first turn would make it.
    let lead = halterio_engine::hive::prepare(&core.workspace, &data, &core.device_id, &bug)
        .expect("a bug's home");
    let long = notes();
    std::fs::write(lead.home.join("NOTES.md"), &long).unwrap();
    assert!(long.len() as u64 > TIDY_MIN_BYTES);

    let night = Arc::new(Mutex::new(at(24, 2)));
    let clock = night.clone();
    let upkeep = HiveUpkeep::new(
        core.workspace.clone(),
        core.sessions.watch_sessions(),
        Arc::new(DocHostMail::new(core.doc_host.clone(), core.workspace.clone())),
        Arc::new(SessionsTidyModel::new(core.sessions.clone(), HarnessId::Mock)),
        data.clone(),
        Arc::new(move || *clock.lock().unwrap()),
        Timing::default(),
    );

    // Off, as every bug starts: a night passes and nothing runs.
    assert!(!core.workspace.hive_bugs()[0].tidy_notes);
    assert_eq!(upkeep.tick().await, Outcome::Nothing);
    assert!(calls.lock().unwrap().texts.is_empty());

    // The person turns it on.
    mutate(json!({"op": "setHiveTidyNotes", "chatId": bug, "on": true}))
        .await
        .unwrap();
    assert!(core.workspace.hive_bugs()[0].tidy_notes);
    let guide = std::fs::read_to_string(
        halterio_engine::hive::prepare(&core.workspace, &data, &core.device_id, &bug)
            .unwrap()
            .home
            .join("LEAD.md"),
    )
    .unwrap();
    assert!(guide.contains("## Tidy-ups") && guide.contains(NOTES_PREV_FILE), "{guide}");

    let outcome = upkeep.tick().await;
    assert!(matches!(outcome, Outcome::Tidied { .. }), "{outcome:?}");
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.texts.len(), 1, "one text-only run");
        assert_eq!(calls.texts[0].0, TIDY_INSTRUCTIONS);
        assert!(calls.texts[0].1.contains("<notes>\n# Checkout: notes"));
        assert!(calls.runs.is_empty(), "no turn in any session");
    }
    // The bug's transcript didn't change.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(typed(&core, &bug).is_empty());

    // What views read: the listing says it was tidied, the old text is there.
    let listed: HomeFiles = client
        .call_as(methods::HIVE_FILES, json!({ "chatId": bug }))
        .await
        .unwrap();
    let file = listed.files.iter().find(|f| f.name == "NOTES.md").unwrap();
    let tidied = file.tidied.expect("tidied");
    assert_eq!(tidied.before, long.len() as u64);
    assert!(tidied.after < tidied.before / 2, "{tidied:?}");
    assert_eq!(file.bytes, tidied.after);
    assert!(listed.files.iter().all(|f| f.name != NOTES_PREV_FILE));
    let prev: HomeFileContent = client
        .call_as(
            methods::HIVE_FILES,
            json!({ "chatId": bug, "file": NOTES_PREV_FILE }),
        )
        .await
        .unwrap();
    assert_eq!(prev.content, long);

    // The next night, the notes long again but the switch off: nothing.
    std::fs::write(lead.home.join("NOTES.md"), notes() + "- more\n").unwrap();
    mutate(json!({"op": "setHiveTidyNotes", "chatId": bug, "on": false}))
        .await
        .unwrap();
    *night.lock().unwrap() = at(25, 2);
    assert_eq!(upkeep.tick().await, Outcome::Nothing);
    assert_eq!(calls.lock().unwrap().texts.len(), 1);

    // Look around: the timer the bug's menu saves. Nothing exists until the
    // person adds it.
    assert!(core.automations.snapshot().automations.is_empty());
    let mut automation = halterio_proto::hive::look_around_automation(
        "Checkout",
        &bug,
        &space,
        HarnessId::Mock,
        "UTC",
    );
    automation.created_at = chrono::Utc::now();
    let saved: halterio_proto::automations::Automation = client
        .call_as(
            methods::SAVE_AUTOMATION,
            json!({ "automation": automation, "confirmFullAccess": false }),
        )
        .await
        .unwrap();
    assert_eq!(saved.name, "Checkout: look around");
    assert!(halterio_proto::hive::has_look_around(&core.automations.snapshot(), &bug));
    core.automations
        .run_now(&saved.id, None, "Run now")
        .await
        .unwrap();
    let sent = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(request) = calls.lock().unwrap().runs.first() {
                return request.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the bug's run started");
    assert!(
        sent.prompt.starts_with("[Halterio automation \"Checkout: look around\""),
        "{}",
        sent.prompt
    );
    assert!(sent.prompt.contains(LOOK_AROUND_MARK));
    assert!(sent.prompt.contains("`sandbox: \"read-only\"`"));
    // A lead's line for an automation's message, as any timer gets.
    assert!(
        sent.prompt
            .contains("An automation the person set up sent this message, not the person"),
        "{}",
        sent.prompt
    );
}
