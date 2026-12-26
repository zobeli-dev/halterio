//! Persistent goals (IM3, docs/design/goals.md) end to end through the
//! engine: a goal is set through the `Goal` RPC as the desktop sets it, the
//! loop sends turn after turn to a scripted harness, and the harness's agent
//! calls the MCP server's real `goal_update` tool (over the engine's RPC, as
//! `halterio mcp` does) when its script says the goal is met.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::goals::{GoalPause, GoalStatus, SessionGoal, is_continuation};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, ToolCall,
};
use halterio_rpc::methods;
use serde_json::json;

const CHAT: &str = "goal-chat";
const PROJECT: &str = "space-goal";

/// What the scripted agent does, by goal turn number.
#[derive(Clone, Default)]
struct Script {
    /// Calls `goal_update { achieved }` on this turn.
    achieve_on: Option<u32>,
    /// Holds this turn until it's interrupted.
    hold_on: Option<u32>,
}

#[derive(Clone)]
struct Agent {
    prompts: Arc<Mutex<Vec<String>>>,
    script: Arc<Mutex<Script>>,
    rpc: Arc<Mutex<Option<Arc<dyn halterio_rpc::RpcService>>>>,
}

/// "turn 3 of 20" in a continuation's first line.
fn turn_of(prompt: &str) -> Option<u32> {
    let first = prompt.lines().next()?;
    let rest = first.split("turn ").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Scripted agent"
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.prompts.lock().unwrap().push(request.prompt.clone());
        let turn = is_continuation(&request.prompt)
            .then(|| turn_of(&request.prompt))
            .flatten();
        let script = self.script.lock().unwrap().clone();
        let hold = turn.is_some() && turn == script.hold_on;
        let achieve = turn.is_some() && turn == script.achieve_on;
        let tools = achieve.then(|| {
            let chat = request
                .mcp
                .as_ref()
                .expect("the run carries the MCP server")
                .env["HALTERIO_CHAT_ID"]
                .clone();
            let service = self
                .rpc
                .lock()
                .unwrap()
                .clone()
                .expect("the rig set the client");
            let client = halterio_rpc::memory_client(service);
            Tools::new(Arc::new(Halterio::with_client(
                client,
                Origin {
                    chat_id: Some(chat),
                    device_id: None,
                },
            )))
        });
        let working = futures::stream::iter(vec![
            Ok(AgentEvent::TextDelta {
                text: format!("Working on turn {turn:?}."),
            }),
            Ok(AgentEvent::ToolCall {
                id: uuid::Uuid::new_v4().to_string(),
                call: ToolCall::Unknown {
                    name: "Bash".into(),
                    input: None,
                },
            }),
        ]);
        let end = futures::stream::once(async move {
            if hold {
                controls.interrupt.cancelled().await;
                return Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: None,
                });
            }
            if let Some(tools) = tools {
                tools
                    .call(
                        "goal_update",
                        json!({ "status": "achieved", "summary": "Every test passes." }),
                    )
                    .await
                    .expect("goal_update is recorded");
            }
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })
        });
        Ok(working.chain(end).boxed())
    }
}

struct Rig {
    core: EngineCore,
    agent: Agent,
    rpc: halterio_rpc::RpcClient,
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

/// An engine on `data`, with `CHAT` in a project under `work` (made once).
fn rig(data: &std::path::Path, work: &std::path::Path, agent: Agent) -> Rig {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(agent.clone()));
    let core = EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    // Runs carry the Halterio MCP server's env only when a port is served;
    // nothing dials it here.
    core.sessions.set_ipc_port(27699);
    *agent.rpc.lock().unwrap() = Some(core.rpc_service());
    if core.workspace.chat(CHAT).unwrap().is_none() {
        std::fs::create_dir_all(work).unwrap();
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
            .create_chat(CHAT, Some(PROJECT), None, None, None)
            .unwrap();
        core.workspace.rename_chat(CHAT, "Tests").unwrap();
        core.workspace
            .set_chat_config(CHAT, &mock_config())
            .unwrap();
    }
    let rpc = halterio_rpc::memory_client(core.rpc_service());
    Rig { core, agent, rpc }
}

fn agent(script: Script) -> Agent {
    Agent {
        prompts: Arc::default(),
        script: Arc::new(Mutex::new(script)),
        rpc: Arc::default(),
    }
}

impl Rig {
    async fn goal_rpc(&self, action: serde_json::Value) -> serde_json::Value {
        self.rpc
            .call(methods::GOAL, json!({ "chatId": CHAT, "action": action }))
            .await
            .expect("the Goal RPC")
    }

    fn goal(&self) -> Option<SessionGoal> {
        self.core.workspace.goal(CHAT)
    }

    fn continuations(&self) -> Vec<String> {
        self.agent
            .prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| is_continuation(p))
            .cloned()
            .collect()
    }

    async fn wait_for(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !done(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}; goal {:#?}; prompts {:#?}",
                self.goal(),
                self.agent.prompts.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_goal_runs_turn_after_turn_until_the_agent_says_it_is_met() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(
        &dir.path().join("data"),
        &dir.path().join("work"),
        agent(Script {
            achieve_on: Some(3),
            ..Script::default()
        }),
    );
    let reply = rig
        .goal_rpc(json!({ "kind": "set", "text": "Make every test pass" }))
        .await;
    assert_eq!(reply["goal"]["status"], "active");

    rig.wait_for("the goal to be met", |rig| {
        rig.goal()
            .is_some_and(|goal| goal.status == GoalStatus::Achieved)
    })
    .await;
    let goal = rig.goal().unwrap();
    assert_eq!(goal.turns_used, 3);
    assert_eq!(goal.summary.as_deref(), Some("Every test passes."));
    // Nothing after the turn that met it.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let sent = rig.continuations();
    assert_eq!(sent.len(), 3, "{sent:#?}");
    for (index, prompt) in sent.iter().enumerate() {
        assert!(
            prompt.contains(&format!("turn {} of 20", index + 1)),
            "{prompt}"
        );
        assert!(prompt.contains("Goal: Make every test pass"), "{prompt}");
        assert!(prompt.contains("`goal_update`"), "{prompt}");
    }
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_budget_of_two_turns_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(
        &dir.path().join("data"),
        &dir.path().join("work"),
        agent(Script::default()),
    );
    rig.goal_rpc(json!({ "kind": "set", "text": "Never quite done", "maxTurns": 2 }))
        .await;
    rig.wait_for("the budget to stop it", |rig| {
        rig.goal()
            .is_some_and(|goal| goal.status == GoalStatus::Paused)
    })
    .await;
    let goal = rig.goal().unwrap();
    assert_eq!(goal.reason, Some(GoalPause::TurnBudget));
    assert_eq!(goal.turns_used, 2);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(rig.continuations().len(), 2);

    // Resume gives it the whole budget again.
    rig.goal_rpc(json!({ "kind": "resume" })).await;
    rig.wait_for("two more turns", |rig| rig.continuations().len() == 4)
        .await;
    rig.wait_for("the budget again", |rig| {
        rig.goal()
            .is_some_and(|goal| goal.status == GoalStatus::Paused && goal.turns_used == 2)
    })
    .await;
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_keeps_the_goal_and_a_turn_it_cut_off_pauses_it() {
    let dir = tempfile::tempdir().unwrap();
    let (data, work) = (dir.path().join("data"), dir.path().join("work"));
    let first = rig(
        &data,
        &work,
        agent(Script {
            hold_on: Some(2),
            ..Script::default()
        }),
    );
    first
        .goal_rpc(json!({ "kind": "set", "text": "Survive a restart", "maxTurns": 5 }))
        .await;
    first
        .wait_for("the second turn to be running", |rig| {
            rig.continuations().len() == 2
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    first.core.shutdown().await;
    drop(first);

    let second = rig(
        &data,
        &work,
        agent(Script {
            achieve_on: Some(1),
            ..Script::default()
        }),
    );
    let goal = second.goal().expect("the goal survived the restart");
    assert_eq!(goal.text, "Survive a restart");
    assert_eq!(goal.status, GoalStatus::Paused);
    assert_eq!(goal.reason, Some(GoalPause::Restarted));
    assert_eq!(goal.turns_used, 2);

    // Resumed, it carries on, and the agent finishes it.
    second.goal_rpc(json!({ "kind": "resume" })).await;
    second
        .wait_for("the goal to be met after the restart", |rig| {
            rig.goal()
                .is_some_and(|goal| goal.status == GoalStatus::Achieved)
        })
        .await;
    assert_eq!(second.goal().unwrap().turns_used, 1);
    second.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_pausing_lets_the_turn_finish_and_starts_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(
        &dir.path().join("data"),
        &dir.path().join("work"),
        agent(Script {
            hold_on: Some(1),
            ..Script::default()
        }),
    );
    rig.goal_rpc(json!({ "kind": "set", "text": "Wait for me" }))
        .await;
    rig.wait_for("the first turn", |rig| rig.continuations().len() == 1)
        .await;
    let reply = rig.goal_rpc(json!({ "kind": "pause" })).await;
    assert_eq!(reply["goal"]["status"], "paused");
    assert_eq!(reply["goal"]["reason"], "paused");
    let reply = rig.goal_rpc(json!({ "kind": "achieve" })).await;
    assert_eq!(reply["goal"]["status"], "achieved");
    let reply = rig.goal_rpc(json!({ "kind": "clear" })).await;
    assert!(reply["goal"].is_null());
    assert!(rig.goal().is_none());
    assert_eq!(rig.continuations().len(), 1);

    // A side chat can't have one.
    rig.core
        .workspace
        .create_chat_with_parent(
            "side",
            Some(PROJECT),
            None,
            Some(mock_config()),
            None,
            Some(CHAT.into()),
        )
        .unwrap();
    let refused = rig
        .rpc
        .call(
            methods::GOAL,
            json!({ "chatId": "side", "action": { "kind": "set", "text": "x" } }),
        )
        .await;
    assert!(refused.is_err());
    rig.core.shutdown().await;
}

/// H11: a goal on a bug the person paused waits, counting nothing, and goes
/// on once the bug is resumed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_bug_s_goal_waits_for_its_resume() {
    let dir = tempfile::tempdir().unwrap();
    let rig = rig(
        &dir.path().join("data"),
        &dir.path().join("work"),
        agent(Script {
            achieve_on: Some(1),
            ..Script::default()
        }),
    );
    let mutate = |params: serde_json::Value| rig.rpc.call(methods::MUTATE, params);
    mutate(json!({ "op": "setHiveBug", "chatId": CHAT, "species": "ant" }))
        .await
        .unwrap();
    mutate(json!({ "op": "setHivePaused", "chatId": CHAT, "paused": true }))
        .await
        .unwrap();
    rig.goal_rpc(json!({ "kind": "set", "text": "Make every test pass" }))
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(rig.continuations().is_empty(), "no turn while paused");
    let goal = rig.goal().unwrap();
    assert_eq!(goal.status, GoalStatus::Active);
    assert_eq!(goal.turns_used, 0);

    mutate(json!({ "op": "setHivePaused", "chatId": CHAT, "paused": false }))
        .await
        .unwrap();
    rig.wait_for("the goal to be met after the resume", |rig| {
        rig.goal()
            .is_some_and(|goal| goal.status == GoalStatus::Achieved)
    })
    .await;
    assert_eq!(rig.continuations().len(), 1);
    rig.core.shutdown().await;
}
