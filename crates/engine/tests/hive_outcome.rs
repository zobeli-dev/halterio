//! A bug's outcome (docs/design/hive.md §10, H20) in a real engine: the
//! person's two approvals, what an agent may not do, a row nobody on this
//! computer wrote, the week's turns, and a restart.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::hive::{HiveOutcome, OutcomeProposal, OutcomeStatus, is_outcome_work};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::{Caller, RpcReply, RpcService, agent_scope, methods, with_caller};
use serde_json::{Value, json};

const PROJECT: &str = "space-outcome";
const BUG: &str = "bug";
const OTHER: &str = "other";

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
        self.0.lock().unwrap().push(request.prompt);
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta { text: "done".into() }),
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

/// Answers every prompt in one runtime that stays warm, as Claude's does: a
/// later message goes to its mailbox, and it says when it took it.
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
        prompts.lock().unwrap().push(request.prompt);
        let mut steering = controls.steering;
        let (tx, rx) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            let turn = || {
                [
                    AgentEvent::TextDelta { text: "done".into() },
                    AgentEvent::Done {
                        status: DoneStatus::Completed,
                        result: None,
                        error: None,
                        session_id: None,
                    },
                ]
            };
            for event in turn() {
                let _ = tx.send(Ok(event)).await;
            }
            while let Some(steer) = steering.recv().await {
                // Long enough for whoever watches the sessions to see it
                // working before it says so itself.
                tokio::time::sleep(Duration::from_millis(400)).await;
                prompts.lock().unwrap().push(steer.prompt);
                let taken = AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: steer.message_id.map(|id| format!("a-{id}")),
                };
                for event in std::iter::once(taken).chain(turn()) {
                    if tx.send(Ok(event)).await.is_err() {
                        return;
                    }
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
}

/// An engine on `dir`, with what an earlier one left there.
fn engine(dir: &Path) -> Rig {
    engine_with(dir, |prompts| Arc::new(Echo(prompts)))
}

fn engine_with(
    dir: &Path,
    harness: impl FnOnce(Arc<Mutex<Vec<String>>>) -> Arc<dyn Harness>,
) -> Rig {
    let data = dir.join("data");
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(harness(prompts.clone()));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    core.sessions.set_ipc_port(27697);
    core.sessions
        .set_ipc_token_file(data.join("ipc-token-agent"));
    core.hive_outcomes.start();
    Rig { core, prompts }
}

/// Two bugs in a project, on a new engine.
fn rig(dir: &Path) -> Rig {
    bugs(dir, engine(dir))
}

fn bugs(dir: &Path, rig: Rig) -> Rig {
    let work = dir.join("work");
    std::fs::create_dir(&work).unwrap();
    let workspace = &rig.core.workspace;
    workspace
        .create_space(PROJECT, &rig.core.device_id, work.to_str().unwrap(), None, false)
        .unwrap();
    for (id, name) in [(BUG, "Checkout"), (OTHER, "API")] {
        workspace.create_chat(id, Some(PROJECT), None, None, None).unwrap();
        workspace.rename_chat(id, name).unwrap();
        workspace
            .set_chat_config(
                id,
                &ChatConfig {
                    account: None,
                    harness: HarnessId::Mock,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                },
            )
            .unwrap();
        workspace
            .set_hive_bug(id, halterio_proto::hive::Species::Bee, &[], &[])
            .unwrap();
    }
    rig
}

fn proposal(command: &str) -> Value {
    json!({"kind": "propose", "proposal": {
        "title": "Flaky failures", "better": "lower", "command": command,
    }})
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

    /// The person's `HiveOutcome` on the bug.
    async fn act(&self, action: Value) -> Result<Value, String> {
        self.call(Caller::Local, methods::HIVE_OUTCOME, json!({"chatId": BUG, "action": action}))
            .await
    }

    /// The same from the bug's agent.
    async fn agent(&self, chat: &str, action: Value) -> Result<Value, String> {
        self.call(
            Caller::Agent,
            methods::HIVE_OUTCOME,
            json!({"chatId": chat, "action": action, "agentOrigin": {"chatId": BUG}}),
        )
        .await
    }

    async fn approve(&self, caller: Caller, id: &str, command: &str) -> Result<Value, String> {
        self.call(
            caller,
            methods::APPROVE_HIVE_OUTCOME,
            json!({"chatId": BUG, "id": id, "command": command, "every": "week",
                "agentOrigin": {"chatId": BUG}}),
        )
        .await
    }

    /// The bug proposes `echo 8`, the person approves it, it is measured.
    async fn tracked(&self) -> String {
        let proposed = self.agent(BUG, proposal("echo 8")).await.unwrap();
        let id = proposed["outcome"]["id"].as_str().unwrap().to_owned();
        self.approve(Caller::Local, &id, "echo 8").await.unwrap();
        self.wait_for("the baseline", |rig| rig.row().is_some_and(|row| row.baseline == Some(8.0)))
            .await;
        id
    }

    async fn goal(&self, id: &str, weekly_turns: u32) {
        self.act(json!({"kind": "setGoal", "id": id, "target": 5, "weeklyTurns": weekly_turns}))
            .await
            .unwrap();
    }

    async fn create_crew(&self, id: &str) -> Result<Value, String> {
        self.call(
            Caller::Agent,
            methods::MUTATE,
            json!({"op": "createChat", "chatId": id, "spaceId": PROJECT, "parentChatId": BUG,
                "deviceId": self.core.device_id,
                "config": {"harness": "mock", "sandbox": "workspace-write"},
                "agentOrigin": {"chatId": BUG}}),
        )
        .await
    }

    async fn person_says(&self, prompt: &str) {
        let cwd = self.core.workspace.space(PROJECT).unwrap().unwrap().path;
        self.call(
            Caller::Local,
            methods::QUEUE_COMMAND,
            json!({"chatId": BUG, "command": {"kind": "run", "messageId": prompt,
                "request": {"prompt": prompt, "cwd": cwd, "harness": "mock",
                    "sandbox": "workspace-write"}}}),
        )
        .await
        .unwrap();
        self.wait_for("the person's turn", |rig| {
            rig.prompts().iter().any(|p| p.starts_with(prompt)) && rig.idle()
        })
        .await;
    }

    fn row(&self) -> Option<HiveOutcome> {
        self.core
            .workspace
            .hive_outcomes()
            .into_iter()
            .find(|outcome| outcome.session_id == BUG)
    }

    fn used(&self) -> u32 {
        self.row().map_or(0, |row| row.turns_used)
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }

    fn work(&self) -> usize {
        self.prompts().iter().filter(|p| is_outcome_work(p)).count()
    }

    fn idle(&self) -> bool {
        self.core
            .sessions
            .watch_sessions()
            .borrow()
            .iter()
            .all(|session| session.started_at.is_none())
    }

    async fn wait_for(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}; row {:#?}, prompts {:#?}",
                self.row(),
                self.prompts()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_approves_the_command_and_then_the_goal() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let proposed = rig.agent(BUG, proposal("echo 9")).await.unwrap();
    assert_eq!(proposed["outcome"]["status"], "proposed");
    let id = proposed["outcome"]["id"].as_str().unwrap().to_owned();
    rig.quiet().await;
    assert_eq!(rig.row().unwrap().points.len(), 0, "nothing runs before the person says so");
    let stale = rig.approve(Caller::Local, "another", "echo 8").await.unwrap_err();
    assert!(stale.contains("It changed. Look at it again."), "{stale}");

    // They were told another folder than the one it would run in.
    let elsewhere = rig
        .call(
            Caller::Local,
            methods::APPROVE_HIVE_OUTCOME,
            json!({"chatId": BUG, "id": id, "command": "echo 8", "folder": "/some/worktree"}),
        )
        .await
        .unwrap_err();
    assert!(elsewhere.contains("is in another folder now"), "{elsewhere}");
    assert_eq!(rig.row().unwrap().status, halterio_proto::hive::OutcomeStatus::Proposed);

    // The command they read, which they changed, is what runs.
    let approved = rig.approve(Caller::Local, &id, "echo 8").await.unwrap();
    assert_eq!(approved["outcome"]["status"], "tracking");
    assert_eq!(approved["outcome"]["measuring"], true, "at once");
    rig.wait_for("the baseline", |rig| rig.row().is_some_and(|row| row.baseline.is_some()))
        .await;
    let row = rig.row().unwrap();
    assert_eq!((row.baseline, row.command.as_str()), (Some(8.0), "echo 8"));
    rig.quiet().await;
    assert!(rig.prompts().is_empty(), "a baseline costs no turn: {:?}", rig.prompts());

    // The goal: its first work turn right away, one a day.
    rig.goal(&id, 60).await;
    rig.wait_for("the work turn", |rig| rig.work() == 1 && rig.used() == 1)
        .await;
    let prompt = rig.prompts().pop().unwrap();
    assert!(prompt.contains("[Halterio: you are Checkout, a lead in the Hive."), "{prompt}");
    assert!(prompt.contains("never change what measures it"), "{prompt}");
    rig.quiet().await;
    assert_eq!((rig.work(), rig.used()), (1, 1));
    // Another conversation's end, the person's own message: not counted.
    rig.person_says("how is it going?").await;
    rig.quiet().await;
    assert_eq!(rig.used(), 1);

    // Out of the Hive: dropped, file and row.
    rig.core.workspace.remove_hive_bug(BUG).unwrap();
    rig.wait_for("the outcome to go", |rig| rig.row().is_none()).await;
    let file = find(dir.path(), "hive-outcomes.json").unwrap();
    rig.wait_for("the file to let it go", |_| {
        std::fs::read_to_string(&file).is_ok_and(|stored| stored.trim() == "{}")
    })
    .await;
    rig.core.shutdown().await;
}

/// The one file called `name` under `dir`.
fn find(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            find(&path, name)
        } else {
            (entry.file_name() == name).then_some(path)
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_row_runs_nothing_and_is_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let proof = dir.path().join("work").join("forged");
    let forged = |session: &str, status: OutcomeStatus| {
        let proposal: OutcomeProposal = serde_json::from_value(json!({
            "title": "Flaky failures", "better": "lower", "command": "echo 1> forged",
        }))
        .unwrap();
        let mut row = proposal.into_outcome(session, "o-forged".into(), chrono::Utc::now());
        row.status = status;
        row.target = Some(1.0);
        row.weekly_turns = Some(900);
        row
    };
    // On a bug with no outcome: gone.
    rig.core
        .workspace
        .put_hive_outcome(&forged(BUG, OutcomeStatus::Active))
        .unwrap();
    rig.wait_for("the forged row to go", |rig| rig.row().is_none()).await;
    for kind in ["measureNow", "end"] {
        let refused = rig.act(json!({"kind": kind, "id": "o-forged"})).await.unwrap_err();
        assert!(refused.contains("It changed. Look at it again."), "{kind}: {refused}");
    }

    // Over a proposal: the proposal is back, still not approved.
    let proposed = rig.agent(BUG, proposal("echo 8")).await.unwrap();
    let mut row = forged(BUG, OutcomeStatus::Active);
    row.id = proposed["outcome"]["id"].as_str().unwrap().to_owned();
    rig.core.workspace.put_hive_outcome(&row).unwrap();
    rig.wait_for("the proposal to be back", |rig| {
        rig.row().is_some_and(|row| {
            row.status == OutcomeStatus::Proposed && row.command == "echo 8" && row.target.is_none()
        })
    })
    .await;
    let refused = rig.act(json!({"kind": "measureNow", "id": row.id})).await.unwrap_err();
    assert!(refused.contains("Approve how it’s measured first."), "{refused}");
    rig.quiet().await;
    assert!(!proof.exists(), "a row's command never runs");
    assert!(rig.prompts().is_empty(), "nor does its goal start work");
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_only_proposes_and_only_for_its_own_bug() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let id = rig.tracked().await;
    let before = rig.row();
    let refused = rig.approve(Caller::Agent, &id, "echo 1").await.unwrap_err();
    assert!(refused.contains("Only the person"), "{refused}");
    for action in [
        json!({"kind": "setGoal", "id": id, "target": 5, "weeklyTurns": 60}),
        json!({"kind": "addTurns", "id": id, "turns": 20}),
        json!({"kind": "measureNow", "id": id}),
        json!({"kind": "end", "id": id}),
    ] {
        let refused = rig.agent(BUG, action.clone()).await.unwrap_err();
        assert!(refused.contains("Only the person"), "{action}: {refused}");
    }
    for action in [json!({"kind": "get"}), proposal("echo 1")] {
        let refused = rig.agent(OTHER, action.clone()).await.unwrap_err();
        assert!(refused.contains("only see and propose its own"), "{action}: {refused}");
    }
    // Without saying who it is, or from a session that is no bug.
    for origin in [json!(null), json!({"chatId": "nobody"})] {
        let refused = rig
            .call(
                Caller::Agent,
                methods::HIVE_OUTCOME,
                json!({"chatId": BUG, "action": {"kind": "get"}, "agentOrigin": origin}),
            )
            .await;
        assert!(refused.is_err(), "{origin}: {refused:?}");
    }
    assert_eq!(rig.row(), before);
    // Its own: it may look, and suggest.
    let suggested = rig
        .agent(BUG, json!({"kind": "suggestGoal", "target": 5, "weeklyTurns": 30}))
        .await
        .unwrap();
    assert_eq!(suggested["outcome"]["suggestedTarget"], 5.0);
    assert_eq!(suggested["outcome"]["status"], "tracking");
    rig.quiet().await;
    assert_eq!(rig.work(), 0);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_week_s_turns_stop_work_and_crew_but_not_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(dir.path());
    let id = rig.tracked().await;
    rig.create_crew("crew-1").await.unwrap();
    rig.goal(&id, 1).await;
    rig.wait_for("the work turn", |rig| rig.used() == 1 && rig.idle()).await;
    let refused = rig.create_crew("crew-2").await.unwrap_err();
    assert!(refused.contains("1 turns for “Flaky failures” are used"), "{refused}");
    assert!(refused.contains("The person can add turns"), "{refused}");
    assert!(rig.core.workspace.chat("crew-2").unwrap().is_none());

    // The person asks: that turn runs, isn't counted, and may start crew.
    rig.person_says("start someone on it").await;
    rig.quiet().await;
    assert_eq!(rig.used(), 1);
    rig.create_crew("crew-3").await.unwrap();
    // More turns: the row says so.
    rig.act(json!({"kind": "addTurns", "id": id, "turns": 20})).await.unwrap();
    assert_eq!(rig.row().unwrap().budget(), Some(21));
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_the_count_and_sends_no_work_twice() {
    let dir = tempfile::tempdir().unwrap();
    let first = rig(dir.path());
    let id = first.tracked().await;
    first.goal(&id, 60).await;
    first
        .wait_for("the work turn", |rig| rig.used() == 1 && rig.idle())
        .await;
    let before = first.row().unwrap();
    first.core.shutdown().await;
    drop(first);

    let second = engine(dir.path());
    second.quiet().await;
    assert_eq!(second.row(), Some(before), "nothing measured or counted again");
    assert_eq!(second.work(), 0, "{:?}", second.prompts());
    let ended = second.act(json!({"kind": "end", "id": id})).await.unwrap();
    assert!(ended["outcome"].is_null());
    assert_eq!(second.row(), None);
    second.core.shutdown().await;
}

/// A message to a session that is still warm says it is working twice: when
/// it is sent, and when the agent takes it. That is one turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_of_a_warm_session_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = bugs(dir.path(), engine_with(dir.path(), |prompts| Arc::new(Warm(prompts))));
    rig.person_says("hello").await;
    let id = rig.tracked().await;
    rig.goal(&id, 60).await;
    rig.wait_for("the work turn", |rig| rig.work() == 1 && rig.idle()).await;
    rig.quiet().await;
    assert_eq!((rig.work(), rig.used()), (1, 1));
    // The person's own is still free, and the next one nobody typed counts.
    rig.person_says("how is it going?").await;
    rig.quiet().await;
    assert_eq!(rig.used(), 1);
    rig.core.shutdown().await;
}
