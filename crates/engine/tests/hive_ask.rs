//! A bug asks another bug (docs/design/hive.md §5, H22) in a real engine: the
//! question starts a turn of the other bug's own, whose final reply comes
//! back once as the asker's next message; and what is refused.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::hive::{Species, is_answer, is_ask};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::{Caller, RpcReply, RpcService, agent_scope, methods, with_caller};
use serde_json::{Value, json};

const PROJECT: &str = "space-ask";

/// Records each prompt. A question, or a message with "slowly", is answered
/// once `answer` is let through.
struct Answering {
    prompts: Arc<Mutex<Vec<String>>>,
    answer: Arc<tokio::sync::Semaphore>,
}

#[async_trait]
impl Harness for Answering {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Answering"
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
        let ask = is_ask(&request.prompt);
        let waits = ask || request.prompt.contains("slowly");
        self.prompts.lock().unwrap().push(request.prompt);
        let answer = self.answer.clone();
        Ok(async_stream(ask, waits, answer))
    }
}

fn async_stream(
    ask: bool,
    waits: bool,
    answer: Arc<tokio::sync::Semaphore>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    futures::stream::once(async move {
        if waits {
            answer.acquire().await.unwrap().forget();
        }
        futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: if ask { "Frozen since Monday." } else if waits { "For you only." } else { "ok" }.into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            }),
        ])
    })
    .flatten()
    .boxed()
}

/// Its runtime stays warm, as Claude's does. A question gets a first line at
/// once, and its answer after a message was written into that same turn.
struct Warm(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl Harness for Warm {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Warm"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let prompts = self.0.clone();
        let mut steering = controls.steering;
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            let say = |text: &str| AgentEvent::TextDelta { text: text.into() };
            let done = || AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            };
            let mut asked = is_ask(&request.prompt);
            prompts.lock().unwrap().push(request.prompt);
            let first = if asked { vec![say("Let me look.")] } else { vec![say("ok"), done()] };
            for event in first {
                let _ = tx.send(Ok(event)).await;
            }
            while let Some(steer) = steering.recv().await {
                prompts.lock().unwrap().push(steer.prompt);
                let taken = AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: steer.message_id.map(|id| format!("a-{id}")),
                };
                let _ = tx.send(Ok(taken)).await;
                // The poll that looks for the answer runs in here.
                if std::mem::take(&mut asked) {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let _ = tx.send(Ok(say("Frozen since Monday."))).await;
                } else {
                    let _ = tx.send(Ok(say("ok"))).await;
                }
                if tx.send(Ok(done())).await.is_err() {
                    return;
                }
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    answer: Arc<tokio::sync::Semaphore>,
}

/// An engine on `dir`, with what an earlier one left there.
fn engine(dir: &std::path::Path) -> Rig {
    engine_with(dir, |prompts, answer| Arc::new(Answering { prompts, answer }))
}

fn engine_with(
    dir: &std::path::Path,
    harness: impl FnOnce(Arc<Mutex<Vec<String>>>, Arc<tokio::sync::Semaphore>) -> Arc<dyn Harness>,
) -> Rig {
    let data = dir.join("data");
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let answer = Arc::new(tokio::sync::Semaphore::new(0));
    let registry = HarnessRegistry::new();
    registry.register(harness(prompts.clone(), answer.clone()));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    core.sessions.set_ipc_port(27697);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    Rig {
        core,
        prompts,
        answer,
    }
}

/// Bugs "Shop" (`shop`) and "API" (`api`), two called "Docs", and a session
/// that is no bug.
fn rig(dir: &std::path::Path) -> Rig {
    bugs(dir, engine(dir))
}

fn bugs(dir: &std::path::Path, rig: Rig) -> Rig {
    let work = dir.join("work");
    std::fs::create_dir(&work).unwrap();
    let workspace = &rig.core.workspace;
    workspace
        .create_space(PROJECT, &rig.core.device_id, work.to_str().unwrap(), None, false)
        .unwrap();
    for (id, name) in [
        ("shop", "Shop"),
        ("api", "API"),
        ("docs-one", "Docs"),
        ("docs-two", "Docs"),
        ("plain", "Plain"),
    ] {
        workspace.create_chat(id, Some(PROJECT), None, None, None).unwrap();
        workspace.rename_chat(id, name).unwrap();
        let config = ChatConfig {
            account: None,
            harness: HarnessId::Mock,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        };
        workspace.set_chat_config(id, &config).unwrap();
        if id != "plain" {
            workspace.set_hive_bug(id, Species::Bee, &[], &[]).unwrap();
        }
    }
    rig
}

impl Rig {
    async fn call(&self, caller: Caller, method: &str, params: Value) -> Result<Value, String> {
        let service: Arc<dyn RpcService> = self.core.rpc_service();
        let service = if caller == Caller::Agent {
            agent_scope::scoped(service)
        } else {
            service
        };
        match with_caller(caller, service.handle(method, params)).await {
            Ok(RpcReply::Value(value)) => Ok(value),
            Ok(_) => panic!("{method} streams"),
            Err(error) => Err(error.to_string()),
        }
    }

    /// `ask_bug` in `from`'s session.
    async fn ask(&self, from: &str, bug: &str, message: &str) -> Result<Value, String> {
        self.call(
            Caller::Agent,
            methods::ASK_HIVE_BUG,
            json!({"chatId": "someone-else", "bug": bug, "message": message,
                "agentOrigin": {"chatId": from}}),
        )
        .await
    }

    async fn pause(&self, bug: &str, paused: bool) {
        self.call(
            Caller::Local,
            methods::MUTATE,
            json!({"op": "setHivePaused", "chatId": bug, "paused": paused}),
        )
        .await
        .unwrap();
    }

    fn count(&self, which: impl Fn(&str) -> bool) -> usize {
        self.prompts.lock().unwrap().iter().filter(|p| which(p)).count()
    }

    fn last(&self, which: impl Fn(&str) -> bool) -> String {
        let prompts = self.prompts.lock().unwrap();
        prompts.iter().rfind(|p| which(p)).cloned().unwrap()
    }

    async fn wait_for(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        while !done(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}; prompts {:#?}",
                self.prompts.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_starts_a_turn_there_and_its_reply_one_here() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let asked = rig.ask("shop", "api", "Is v2 frozen?").await.unwrap();
    assert_eq!(asked, json!({"bug": "API", "chatId": "api"}));
    rig.wait_for("the question", |rig| rig.count(is_ask) == 1).await;
    let question = rig.last(is_ask);
    assert!(question.contains("Is v2 frozen?") && question.contains("Shop"), "{question}");
    assert!(question.contains("it isn't the person speaking"), "{question}");
    assert!(question.contains("Answer it in your final reply"), "{question}");

    // It can't ask back while its asker waits; its reply is the answer.
    let refused = rig.ask("api", "Shop", "Why?").await.unwrap_err();
    assert!(refused.contains("is waiting for your answer"), "{refused}");
    assert_eq!(rig.count(is_answer), 0, "not before its turn ends");
    rig.answer.add_permits(1);
    rig.wait_for("the answer", |rig| rig.count(is_answer) == 1).await;
    let answer = rig.last(is_answer);
    assert!(answer.contains("“API”, chat api, answered your question:\nFrozen since Monday."), "{answer}");
    assert!(answer.contains("you lead this crew as Shop"), "{answer}");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!((rig.count(is_ask), rig.count(is_answer)), (1, 1), "once each");
    // Answered: now it may ask.
    rig.ask("api", "Shop", "Why?").await.unwrap();
    rig.core.shutdown().await;
}

/// The engine stops while the other bug works on its answer: the question
/// isn't asked again, and the asker hears how it ended, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_neither_asks_twice_nor_loses_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let first = rig(dir.path());
    first.ask("shop", "api", "Is v2 frozen?").await.unwrap();
    first
        .wait_for("the question", |rig| rig.count(is_ask) == 1)
        .await;
    first.core.shutdown().await;
    drop(first);

    let second = engine(dir.path());
    second.answer.add_permits(1);
    second
        .wait_for("the answer, or why there is none", |rig| rig.count(is_answer) == 1)
        .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(second.count(is_answer), 1);
    let doc = second.core.doc_host.open("api").unwrap();
    let asked = doc
        .doc()
        .read_commands()
        .unwrap()
        .iter()
        .filter(|command| {
            matches!(&command.payload, halterio_doc::SessionCommandPayload::Run { request, .. }
                if is_ask(&request.prompt))
        })
        .count();
    assert_eq!(asked, 1);
    second.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_can_t_be_asked_is_refused_with_a_sentence() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    for (from, bug, message, expected) in [
        ("shop", "Shop", "?", "That’s you."),
        ("shop", "Plain", "?", "No bug in the Hive is called “Plain”"),
        ("shop", "plain", "?", "No bug in the Hive"),
        ("shop", "Docs", "?", "docs-one, docs-two"),
        ("shop", "api", "  ", "Say what you want to ask."),
        ("plain", "api", "?", "Only a bug in the Hive"),
    ] {
        let refused = rig.ask(from, bug, message).await.unwrap_err();
        assert!(refused.contains(expected), "{from} → {bug}: {refused}");
    }
    let long = "x".repeat(halterio_proto::hive::ASK_CHARS + 1);
    assert!(rig.ask("shop", "api", &long).await.is_err());
    rig.pause("api", true).await;
    let refused = rig.ask("shop", "api", "?").await.unwrap_err();
    assert!(refused.contains("“API” is paused"), "{refused}");
    rig.pause("api", false).await;

    for _ in 0..halterio_proto::hive::MAX_OPEN_ASKS {
        rig.ask("shop", "docs-one", "?").await.unwrap();
    }
    let refused = rig.ask("shop", "api", "?").await.unwrap_err();
    assert!(refused.contains("3 questions waiting"), "{refused}");
    // One at a time there: each question gets a turn of its own.
    rig.wait_for("the first question", |rig| rig.count(is_ask) == 1).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.count(is_ask), 1);
    rig.answer.add_permits(1);
    rig.wait_for("the second", |rig| rig.count(is_ask) == 2).await;
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_to_a_paused_bug_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    rig.ask("shop", "api", "Is v2 frozen?").await.unwrap();
    rig.wait_for("the question", |rig| rig.count(is_ask) == 1).await;
    rig.pause("shop", true).await;
    rig.answer.add_permits(1);
    rig.wait_for("the answer to be held", |rig| {
        halterio_proto::hive::bug(&rig.core.workspace.hive_bugs(), "shop")
            .is_some_and(|bug| bug.held == 1)
    })
    .await;
    assert_eq!(rig.count(is_answer), 0);
    let before = rig.prompts.lock().unwrap().len();
    rig.pause("shop", false).await;
    rig.wait_for("the resume message", |rig| rig.prompts.lock().unwrap().len() > before)
        .await;
    let resume = rig.last(|p| p.contains("Frozen since Monday."));
    assert!(halterio_engine::hive_pause::is_resume(&resume), "{resume}");
    rig.core.shutdown().await;
}

/// The person writes to the asked bug while it works on the answer: their
/// message starts the next turn at once, and what that one says isn't the
/// asker's.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_to_the_person_isnt_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    rig.ask("shop", "api", "Is v2 frozen?").await.unwrap();
    rig.wait_for("the question", |rig| rig.count(is_ask) == 1).await;
    rig.call(
        Caller::Local,
        methods::QUEUE_MESSAGE,
        json!({"chatId": "api", "text": "Look at the login, slowly", "holdForTurnEnd": true}),
    )
    .await
    .unwrap();
    rig.answer.add_permits(1);
    rig.wait_for("the person's turn", |rig| rig.count(|p| p.contains("slowly")) == 1).await;
    // Told while that turn still runs.
    rig.wait_for("the answer", |rig| rig.count(is_answer) == 1).await;
    let answer = rig.last(is_answer);
    assert!(answer.contains("answered your question:\nFrozen since Monday."), "{answer}");
    rig.answer.add_permits(1);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.count(is_answer), 1);
    assert_eq!(rig.count(|p| p.contains("For you only.")), 0);
    rig.core.shutdown().await;
}

/// The person writes into the turn that works on the answer. The turn goes
/// on, so what it said before that isn't the answer yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_into_the_asked_turn_doesnt_cut_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let rig = bugs(dir.path(), engine_with(dir.path(), |prompts, _| Arc::new(Warm(prompts))));
    rig.ask("shop", "api", "Is v2 frozen?").await.unwrap();
    rig.wait_for("the question", |rig| rig.count(is_ask) == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    rig.call(
        Caller::Local,
        methods::QUEUE_COMMAND,
        json!({"chatId": "api", "command": {"kind": "steer", "messageId": "hurry", "prompt": "Hurry"}}),
    )
    .await
    .unwrap();
    rig.wait_for("the answer", |rig| rig.count(is_answer) == 1).await;
    let answer = rig.last(is_answer);
    assert!(answer.contains("answered your question:\nFrozen since Monday."), "{answer}");
    rig.core.shutdown().await;
}
