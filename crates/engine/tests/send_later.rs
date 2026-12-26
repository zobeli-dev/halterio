//! Send later (IM14, docs/design/send-later.md), end to end on an assembled
//! engine with no window: a queued message with a time waits in the
//! session's queue until then and goes out by itself, after a restart too.
//!
//! - it sends on its own when due, and not before;
//! - rows behind a waiting one go first; a due one waits for a running turn;
//! - its time can be changed or cleared, and it can be removed or sent now;
//! - a time that passed while the engine was off sends at the next boot,
//!   although a restored queue is otherwise frozen;
//! - it pauses an active goal when it goes, not while it waits (IM3).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::goals::{GoalPause, GoalStatus, SessionGoal};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};

const CHAT: &str = "chat-send-later";

/// Each turn hangs until the test sends on `finish`, unless `auto`.
struct Agent {
    auto: bool,
    finish: tokio::sync::broadcast::Sender<()>,
    prompts: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for Agent {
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
        self.prompts.lock().unwrap().push(request.prompt.clone());
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "sess-later".into(),
            assistant_message_id: format!("a-{}", uuid::Uuid::new_v4()),
        };
        let done = AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("sess-later".into()),
        };
        let mut finish = self.finish.subscribe();
        let auto = self.auto;
        Ok(futures::stream::iter(vec![Ok(started)])
            .chain(futures::stream::once(async move {
                if !auto {
                    let _ = finish.recv().await;
                }
                Ok(done)
            }))
            .boxed())
    }
}

struct Rig {
    core: EngineCore,
    finish: tokio::sync::broadcast::Sender<()>,
    prompts: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn assemble(data: &std::path::Path, auto: bool) -> Self {
        let (finish, _) = tokio::sync::broadcast::channel(16);
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Agent {
            auto,
            finish: finish.clone(),
            prompts: prompts.clone(),
        }));
        let core = EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
        Self {
            core,
            finish,
            prompts,
        }
    }

    async fn new(auto: bool) -> Self {
        let dir = tempfile::tempdir().unwrap().keep();
        let rig = Self::assemble(&dir.join("data"), auto);
        rig.create_chat().await;
        rig
    }

    async fn create_chat(&self) {
        let client = halterio_rpc::memory_client(self.core.rpc_service());
        client
            .call(
                halterio_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": self.core.device_id,
                }),
            )
            .await
            .expect("createChat");
        // Pre-titled, so the titler never runs a turn of its own.
        self.core
            .workspace
            .rename_chat(CHAT, "Pre-titled")
            .expect("rename chat");
    }

    fn sent(&self, text: &str) -> bool {
        self.prompts.lock().unwrap().iter().any(|p| p == text)
    }

    fn queue(&self) -> Vec<String> {
        self.core
            .doc_host
            .open(CHAT)
            .ok()
            .and_then(|h| h.doc().read_queue().ok())
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.text)
            .collect()
    }

    /// The queue and the prompts, for a failed assertion.
    fn state(&self) -> String {
        let now = chrono::Utc::now().timestamp_millis();
        let rows: Vec<String> = self
            .core
            .doc_host
            .open(CHAT)
            .ok()
            .and_then(|h| h.doc().read_queue().ok())
            .unwrap_or_default()
            .into_iter()
            .map(|row| {
                format!(
                    "{} {:?} sendAt={:?} (in {:?} ms) gate={:?}",
                    row.id,
                    row.text,
                    row.send_at,
                    row.send_at.map(|at| at - now),
                    row.delivery_gate
                )
            })
            .collect();
        format!(
            "queue {rows:#?}; prompts {:?}",
            self.prompts.lock().unwrap()
        )
    }

    fn later(&self, text: &str, in_ms: i64) -> String {
        let at = chrono::Utc::now().timestamp_millis() + in_ms;
        self.core
            .doc_host
            .queue_message_at(CHAT, text, Vec::new(), true, Some(at))
            .expect("queue a scheduled message")
    }

    fn plain(&self, text: &str) -> String {
        self.core
            .doc_host
            .queue_message(CHAT, text, Vec::new())
            .expect("queue a message")
    }

    async fn wait_for(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}; prompts {:?}; queue {:?}",
                self.prompts.lock().unwrap(),
                self.queue()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_message_sends_by_itself_when_due() {
    let rig = Rig::new(true).await;
    rig.later("in a moment", 1_500);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!rig.sent("in a moment"), "not before its time");
    assert_eq!(rig.queue(), ["in a moment"], "it waits in the queue");
    let started = std::time::Instant::now();
    rig.wait_for("the scheduled message to send", |rig| {
        rig.sent("in a moment")
    })
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it went when due, not on a later tick: {:?}",
        started.elapsed()
    );
    rig.wait_for("the queue to empty", |rig| rig.queue().is_empty())
        .await;
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_behind_a_waiting_message_go_first() {
    let rig = Rig::new(true).await;
    rig.later("tomorrow", 3_600_000);
    rig.plain("now");
    rig.wait_for("the ordinary message to send", |rig| rig.sent("now"))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!rig.sent("tomorrow"));
    assert_eq!(rig.queue(), ["tomorrow"]);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_due_message_waits_for_the_running_turn_and_its_place_in_line() {
    let rig = Rig::new(false).await;
    rig.plain("opening");
    rig.wait_for("the first turn to start", |rig| rig.sent("opening"))
        .await;
    rig.plain("queued first");
    rig.later("due soon", 300);
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert!(!rig.sent("due soon"), "a running turn goes first");
    assert_eq!(rig.queue(), ["queued first", "due soon"]);
    let _ = rig.finish.send(());
    rig.wait_for("the row ahead of it to go", |rig| rig.sent("queued first"))
        .await;
    assert!(!rig.sent("due soon"), "one turn at a time");
    let _ = rig.finish.send(());
    rig.wait_for("the due message to go next", |rig| rig.sent("due soon"))
        .await;
    let _ = rig.finish.send(());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn its_time_can_change_or_go_and_it_can_be_removed() {
    let rig = Rig::new(true).await;
    let moved = rig.later("moved up", 3_600_000);
    let cleared = rig.later("cleared", 3_600_000);
    let removed = rig.later("removed", 3_600_000);
    let host = &rig.core.doc_host;

    let soon = chrono::Utc::now().timestamp_millis() + 400;
    assert!(
        host.set_queued_message_time(CHAT, &moved, Some(soon))
            .unwrap()
    );
    rig.wait_for("the moved-up message to send", |rig| rig.sent("moved up"))
        .await;

    // No time: an ordinary queued message, which an idle session sends.
    assert!(
        host.set_queued_message_time(CHAT, &cleared, None).unwrap(),
        "clearing a waiting row's time; cleared={cleared}; {}",
        rig.state()
    );
    rig.wait_for("the cleared message to send", |rig| rig.sent("cleared"))
        .await;
    assert!(
        !host.set_queued_message_time(CHAT, &cleared, None).unwrap(),
        "already sent"
    );

    assert!(host.remove_queued_message(CHAT, &removed).await.unwrap());
    assert!(rig.queue().is_empty());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_now_sends_a_scheduled_message_at_once() {
    let rig = Rig::new(true).await;
    let id = rig.later("right now instead", 3_600_000);
    assert!(rig.core.doc_host.send_queued_now(CHAT, &id).await.unwrap());
    rig.wait_for("the message to send", |rig| rig.sent("right now instead"))
        .await;
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_a_waiting_message_and_sends_one_that_came_due_while_off() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let before = Rig::assemble(&data, true);
    before.create_chat().await;
    before.later("due while off", 1_000);
    // In the book as the write returns, not when a drain gets to it: an
    // engine quitting right now still comes back for it.
    assert!(
        std::fs::read_to_string(data.join("send-later.json")).is_ok_and(|book| book.contains(CHAT)),
        "the book names the chat as soon as the message is queued"
    );
    before.later("next week", 7 * 24 * 3_600_000);
    before.core.shutdown().await;
    drop(before);
    assert!(
        std::fs::read_to_string(data.join("send-later.json"))
            .unwrap()
            .contains(CHAT),
        "the host remembers to come back"
    );
    // The engine is off when the first one comes due.
    tokio::time::sleep(Duration::from_millis(1_500)).await;

    let after = Rig::assemble(&data, true);
    after
        .wait_for("the overdue message to send at boot", |rig| {
            rig.sent("due while off")
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!after.sent("next week"));
    assert_eq!(after.queue(), ["next week"], "the other one still waits");
    after.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_message_pauses_an_active_goal_when_it_goes() {
    let rig = Rig::new(false).await;
    rig.core
        .workspace
        .put_goal(&SessionGoal::new(
            CHAT,
            "Keep the build green",
            None,
            None,
            chrono::Utc::now(),
        ))
        .unwrap();
    rig.later("my own message", 2_500);
    // Waiting, it is nobody's message yet: the goal stays active.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let goal = rig.core.workspace.goal(CHAT).unwrap();
    assert_eq!(goal.status, GoalStatus::Active, "{goal:?}");
    rig.wait_for("the goal to pause for the message", |rig| {
        rig.core
            .workspace
            .goal(CHAT)
            .is_some_and(|goal| goal.status == GoalStatus::Paused)
    })
    .await;
    assert_eq!(
        rig.core.workspace.goal(CHAT).unwrap().reason,
        Some(GoalPause::UserMessage)
    );
    // A goal turn may be running; the message goes when it ends.
    for _ in 0..3 {
        let _ = rig.finish.send(());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    rig.wait_for("the scheduled message to send", |rig| {
        let _ = rig.finish.send(());
        rig.sent("my own message")
    })
    .await;
    let _ = rig.finish.send(());
    rig.core.shutdown().await;
}
