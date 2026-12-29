//! An agent asks the person with a dialog (docs/design/agent-dialogs.md), end
//! to end through the engine: the MCP server's real `ask_with_dialog` puts it
//! in the chat and on the session's row, the turn ends, and the person's
//! answer starts the next one. A restart keeps it open, the first answer
//! wins, and an agent can neither answer nor ask in another session.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_doc::dialog::{find_dialog, find_done};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::dialogs::{Block, DialogOutcome};
use halterio_proto::view::display_status;
use halterio_proto::{
    AgentEvent, ChatConfig, ChatIndicator, DoneStatus, HarnessId, Model, ReasoningLevel,
    RunRequest, SandboxLevel, SteeringMode,
};
use halterio_rpc::{Caller, RpcReply, RpcService, agent_scope, methods};
use serde_json::{Value, json};

const CHAT: &str = "asking-chat";
const OTHER: &str = "other-chat";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x01\x08\x06\0\0\0\0\0\0\0";

/// Records each prompt. One with "slowly" ends once `finish` is let through.
struct Recording {
    prompts: Arc<Mutex<Vec<String>>>,
    finish: Arc<tokio::sync::Semaphore>,
}

#[async_trait]
impl Harness for Recording {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Recording"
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
        let slowly = request.prompt.contains("slowly");
        self.prompts.lock().unwrap().push(request.prompt);
        let finish = self.finish.clone();
        Ok(futures::stream::once(async move {
            if slowly {
                finish.acquire().await.unwrap().forget();
            }
            futures::stream::iter(vec![
                Ok(AgentEvent::TextDelta { text: "ok".into() }),
                Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                }),
            ])
        })
        .flatten()
        .boxed())
    }
}

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    finish: Arc<tokio::sync::Semaphore>,
}

/// An engine on `dir`, with what an earlier one left there.
fn engine(dir: &std::path::Path) -> Rig {
    start(dir).unwrap()
}

fn start(dir: &std::path::Path) -> Result<Rig, halterio_engine::EngineError> {
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let finish = Arc::new(tokio::sync::Semaphore::new(0));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Recording {
        prompts: prompts.clone(),
        finish: finish.clone(),
    }));
    let core = EngineCore::assemble(&dir.join("data"), Arc::new(registry), HarnessId::Mock, None)?;
    Ok(Rig {
        core,
        prompts,
        finish,
    })
}

/// The next engine on `dir`, once the one before let go of it: an MCP client
/// that is gone ends its connection a moment later.
async fn restarted(dir: &std::path::Path, before: Rig) -> Rig {
    before.core.shutdown().await;
    drop(before);
    for _ in 0..200 {
        if let Ok(rig) = start(dir) {
            return rig;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine(dir)
}

/// [`engine`] with two sessions in a project.
fn rig(dir: &std::path::Path) -> Rig {
    let rig = engine(dir);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let workspace = &rig.core.workspace;
    workspace
        .create_space(
            "space",
            &rig.core.device_id,
            work.to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    for chat in [CHAT, OTHER] {
        let config = ChatConfig {
            harness: HarnessId::Mock,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            account: None,
        };
        workspace
            .create_chat(chat, Some("space"), None, Some(config), None)
            .unwrap();
    }
    rig
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("never happened: {what}"));
}

impl Rig {
    fn tools(&self, chat: &str) -> Tools {
        Tools::new(Arc::new(Halterio::with_client(
            halterio_rpc::memory_client(self.core.rpc_service()),
            Origin {
                chat_id: Some(chat.into()),
                device_id: None,
            },
        )))
    }

    async fn call(&self, caller: Caller, method: &str, params: Value) -> Result<Value, String> {
        let service: Arc<dyn RpcService> = self.core.rpc_service();
        let service = if caller == Caller::Agent {
            agent_scope::scoped(service)
        } else {
            service
        };
        match halterio_rpc::with_caller(caller, service.handle(method, params)).await {
            Ok(RpcReply::Value(value)) => Ok(value),
            Ok(_) => panic!("{method} streams"),
            Err(error) => Err(error.to_string()),
        }
    }

    /// The titles of the dialogs the chat's row lists.
    fn open(&self) -> Vec<String> {
        self.core
            .workspace
            .watch_session_rows()
            .borrow()
            .iter()
            .filter(|row| row.chat_id == CHAT)
            .flat_map(|row| &row.open_dialogs)
            .map(|open| open.title.clone())
            .collect()
    }

    fn status(&self) -> ChatIndicator {
        let chat = self.core.workspace.chat(CHAT).unwrap().unwrap();
        let rows = self.core.workspace.watch_session_rows();
        let rows = rows.borrow();
        let row = rows.iter().find(|row| row.chat_id == CHAT);
        // Days later: an idle row with a dialog never goes stale.
        display_status(&chat, row, chrono::Utc::now() + chrono::Duration::days(3))
    }

    fn entries(&self) -> Vec<halterio_doc::SessionMessageEntry> {
        self.core
            .doc_host
            .open(CHAT)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}

fn ask(title: &str) -> Value {
    json!({
        "title": title,
        "blocks": [{ "type": "choice", "label": "Which one?", "options": [
            { "label": "Round" }, { "label": "Square", "suggested": true },
        ] }],
    })
}

fn answer(dialog: &str, pick: usize) -> Value {
    json!({ "chatId": CHAT, "dialogId": dialog,
            "response": { "answers": [{ "id": "q1", "picks": [pick] }] } })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dialog_asked_mid_turn_is_answered_with_the_next_one() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let shot = dir.path().join("round.png");
    std::fs::write(&shot, PNG).unwrap();
    rig.core
        .doc_host
        .queue_message_at(CHAT, "work slowly", vec![], false, None)
        .unwrap();
    until("the turn starts", || rig.prompts().len() == 1).await;

    let tools = rig.tools(CHAT);
    let reply = tools
        .call(
            "ask_with_dialog",
            json!({
                "title": "Checkout button",
                "blocks": [
                    { "type": "text", "text": "Two shapes." },
                    { "type": "choice", "label": "Which one?", "options": [
                        { "label": "Round", "image": shot }, { "label": "Square" },
                    ] },
                ],
            }),
        )
        .await
        .expect("the dialog opens");
    let id = reply["dialogId"].as_str().unwrap().to_owned();
    until("the row lists it", || rig.open() == ["Checkout button"]).await;

    // Its picture is a copy in Halterio's folder, not the agent's file.
    let entries = rig.entries();
    let dialog = find_dialog(&entries, &id)
        .expect("the dialog is in the chat")
        .clone();
    let picture = dialog.pictures().next().unwrap();
    assert_eq!(picture.name, "round.png");
    assert_ne!(std::path::Path::new(&picture.path), shot);
    assert_eq!(std::fs::read(&picture.path).unwrap(), PNG);
    assert!(matches!(dialog.blocks[0], Block::Text { .. }));

    // An answer that doesn't fit is refused and the dialog stays open.
    let refused = rig
        .call(Caller::Local, methods::RESOLVE_DIALOG, answer(&id, 7))
        .await
        .unwrap_err();
    assert!(refused.contains("Pick one of the options."), "{refused}");
    // The agent is still in its turn: the answer waits for the end of it.
    rig.call(Caller::Local, methods::RESOLVE_DIALOG, answer(&id, 0))
        .await
        .unwrap();
    until("the row drops it", || rig.open().is_empty()).await;
    assert_eq!(rig.prompts().len(), 1);
    let entries = rig.entries();
    let (outcome, response) = find_done(&entries, &id).expect("how it ended is kept");
    assert_eq!(outcome, DialogOutcome::Answered);
    assert_eq!(response.unwrap().answers[0].picks, [0]);
    // The first answer won.
    let late = rig
        .call(Caller::Local, methods::RESOLVE_DIALOG, answer(&id, 1))
        .await
        .unwrap_err();
    assert!(late.contains("isn’t open any more"), "{late}");

    rig.finish.add_permits(1);
    until("the answer starts a turn", || rig.prompts().len() == 2).await;
    let prompt = rig.prompts()[1].clone();
    assert!(
        prompt.contains("My answers to “Checkout button”:") && prompt.contains("Round"),
        "{prompt}"
    );
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_open_dialog_needs_the_person_and_outlives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let first = rig(dir.path());
    let reply = first
        .tools(CHAT)
        .call("ask_with_dialog", ask("Shape"))
        .await
        .unwrap();
    let id = reply["dialogId"].as_str().unwrap().to_owned();
    until("the row lists it", || first.open() == ["Shape"]).await;
    // No turn ran, and none does: only its answer starts one.
    assert_eq!(first.status(), ChatIndicator::AwaitingInput);
    assert!(first.prompts().is_empty());
    let rows = first.core.workspace.watch_session_rows();
    let second = restarted(dir.path(), first).await;
    let kept = rows
        .borrow()
        .iter()
        .any(|row| row.chat_id == CHAT && row.open_dialogs.len() == 1);
    assert!(kept, "the row keeps it while the engine is off");
    until("the row still lists it", || second.open() == ["Shape"]).await;
    assert_eq!(second.status(), ChatIndicator::AwaitingInput);
    second
        .call(
            Caller::Local,
            methods::RESOLVE_DIALOG,
            json!({ "chatId": CHAT, "dialogId": id, "skip": true }),
        )
        .await
        .unwrap();
    until("skipping tells the agent", || second.prompts().len() == 1).await;
    assert!(second.prompts()[0].contains("I’m skipping “Shape”"));
    until("the row drops it", || second.open().is_empty()).await;
    assert_ne!(second.status(), ChatIndicator::AwaitingInput);

    // Nothing comes back with the next start.
    let third = restarted(dir.path(), second).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(third.open().is_empty());
    third.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_takes_its_dialogs_back_and_cant_pile_them_up() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let tools = rig.tools(CHAT);
    let mut ids = Vec::new();
    for title in ["One", "Two", "Three"] {
        let reply = tools.call("ask_with_dialog", ask(title)).await.unwrap();
        ids.push(reply["dialogId"].as_str().unwrap().to_owned());
    }
    let refused = tools
        .call("ask_with_dialog", ask("Four"))
        .await
        .unwrap_err();
    assert!(
        refused.contains("3 dialogs from you to answer"),
        "{refused}"
    );

    let reply = tools
        .call("close_dialog", json!({ "dialogId": ids[1] }))
        .await
        .unwrap();
    assert_eq!(reply["closed"], 1);
    until("the row drops that one", || rig.open() == ["One", "Three"]).await;
    let reply = tools.call("close_dialog", json!({})).await.unwrap();
    assert_eq!(reply["closed"], 2);
    let reply = tools.call("close_dialog", json!({})).await.unwrap();
    assert_eq!(reply["closed"], 0);
    until("the row lists none", || rig.open().is_empty()).await;
    let entries = rig.entries();
    assert!(ids.iter().all(|id| {
        find_done(&entries, id).is_some_and(|(outcome, _)| outcome == DialogOutcome::Withdrawn)
    }));
    assert!(rig.prompts().is_empty(), "taking one back says nothing");
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_asks_only_in_its_own_session_and_never_answers() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let dialog = json!({ "title": "T", "blocks": [{ "type": "input", "label": "Name" }] });
    let own = json!({ "chatId": CHAT, "dialog": dialog, "agentOrigin": { "chatId": CHAT } });
    let id = rig
        .call(Caller::Agent, methods::OPEN_DIALOG, own)
        .await
        .unwrap()["dialogId"]
        .as_str()
        .unwrap()
        .to_owned();

    let elsewhere = json!({ "chatId": OTHER, "dialog": dialog, "agentOrigin": { "chatId": CHAT } });
    let refused = rig
        .call(Caller::Agent, methods::OPEN_DIALOG, elsewhere)
        .await
        .unwrap_err();
    assert!(
        refused.contains("only ask with a dialog in its own session"),
        "{refused}"
    );
    let foreign = json!({ "chatId": CHAT, "dialogId": id, "agentOrigin": { "chatId": OTHER } });
    assert!(
        rig.call(Caller::Agent, methods::CLOSE_DIALOG, foreign)
            .await
            .is_err()
    );
    let unnamed = json!({ "chatId": CHAT, "dialog": dialog });
    assert!(
        rig.call(Caller::Agent, methods::OPEN_DIALOG, unnamed)
            .await
            .is_err()
    );
    // Its own question, in the person's name.
    let mut forged = json!({ "chatId": CHAT, "dialogId": id, "agentOrigin": { "chatId": CHAT },
        "response": { "answers": [{ "id": "q1", "text": "yes" }] } });
    assert!(
        rig.call(Caller::Agent, methods::RESOLVE_DIALOG, forged.take())
            .await
            .is_err()
    );

    // A picture that names a file, not an image sent along.
    let file = json!({ "chatId": CHAT, "agentOrigin": { "chatId": CHAT }, "dialog": {
        "title": "T", "approval": true,
        "blocks": [{ "type": "image", "picture": { "path": "/etc/passwd" } }] } });
    let refused = rig
        .call(Caller::Agent, methods::OPEN_DIALOG, file)
        .await
        .unwrap_err();
    assert!(refused.contains("has no image with it"), "{refused}");
    until("only its own is open", || rig.open() == ["T"]).await;
    assert!(rig.prompts().is_empty());
    rig.core.shutdown().await;
}
