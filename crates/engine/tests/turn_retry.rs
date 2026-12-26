//! Turn reliability (IM20) against a scripted harness: a turn that fails on a
//! transient provider error is retried, a message or Stop ends the retry, the
//! queue waits behind it, and a turn the harness never starts fails after the
//! start timeout. Time is controlled by calling `TurnRetries::review` with the
//! moment to act as of: the first retry is due 10 s after a failure, and no
//! test runs that long, so the service's own ticks stay out of it.
//! `HALTERIO_TURN_START_TIMEOUT_MS` is 1.5 s for the whole binary.

use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::stream::BoxStream;

use halterio_doc::{MessagePart, MessageRole, SessionCommandPayload, SessionMessageEntry};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::turn_retry::{TurnRetry, TurnRetryAction, TurnRetryState};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};

const CHAT: &str = "chat-retry";
const DEVICE: &str = "dev-retry";
const SPACE: &str = "space-retry";
const OVERLOADED: &str = "Claude is overloaded right now — try again shortly.";
const DROPPED: &str =
    "stream disconnected before completion: stream closed before response.completed";

type RequestLog = Arc<Mutex<Vec<RunRequest>>>;
type Script = Arc<dyn Fn(usize) -> Vec<AgentEvent> + Send + Sync>;

fn start_timeout_for_tests() {
    static ONCE: Once = Once::new();
    // SAFETY: set once, before any engine of this binary reads it.
    ONCE.call_once(|| unsafe { std::env::set_var("HALTERIO_TURN_START_TIMEOUT_MS", "1500") });
}

fn run_request(prompt: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env: Default::default(),
    }
}

fn started() -> AgentEvent {
    AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: "hs-1".into(),
        assistant_message_id: "a-1".into(),
    }
}

fn done(status: DoneStatus, error: Option<&str>) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: error.map(str::to_owned),
        session_id: Some("hs-1".into()),
    }
}

/// Refused before any output, the way Claude Code ends after its own retries.
fn overloaded() -> Vec<AgentEvent> {
    vec![
        started(),
        AgentEvent::Error {
            message: OVERLOADED.into(),
        },
        done(DoneStatus::Errored, None),
    ]
}

/// Cut off mid-reply, the way Codex ends after a dropped stream.
fn dropped_midway() -> Vec<AgentEvent> {
    vec![
        started(),
        AgentEvent::TextDelta {
            text: "Half of the answer".into(),
        },
        done(DoneStatus::Errored, Some(DROPPED)),
    ]
}

fn completed() -> Vec<AgentEvent> {
    vec![
        started(),
        AgentEvent::TextDelta {
            text: "done".into(),
        },
        done(DoneStatus::Completed, None),
    ]
}

/// Plays one script per run. A script with no `Done` holds its turn until the
/// engine interrupts it. A steerable one parks between turns and plays the
/// next script per message in its mailbox, after its boundary.
struct Scripted {
    requests: RequestLog,
    script: Script,
    steerable: bool,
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
        self.steerable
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
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let call = {
            let mut log = self.requests.lock().unwrap();
            log.push(request);
            log.len() - 1
        };
        let events = (self.script)(call);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (requests, script, steerable) =
            (self.requests.clone(), self.script.clone(), self.steerable);
        tokio::spawn(async move {
            let mut ended = false;
            for event in events {
                ended |= matches!(event, AgentEvent::Done { .. });
                let _ = tx.send(Ok(event));
            }
            loop {
                if ended && !steerable {
                    return;
                }
                tokio::select! {
                    () = controls.interrupt.cancelled() => {
                        let _ = tx.send(Ok(done(DoneStatus::Interrupted, None)));
                        return;
                    }
                    message = controls.steering.recv(), if steerable => {
                        let Some(message) = message else { return };
                        let call = {
                            let mut log = requests.lock().unwrap();
                            log.push(run_request(&message.prompt));
                            log.len() - 1
                        };
                        let _ = tx.send(Ok(AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                        }));
                        ended = false;
                        for event in script(call) {
                            ended |= matches!(event, AgentEvent::Done { .. });
                            let _ = tx.send(Ok(event));
                        }
                    }
                }
            }
        });
        Ok(
            futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) })
                .boxed(),
        )
    }
}

struct Fixture {
    core: EngineCore,
    requests: RequestLog,
    dir: std::path::PathBuf,
    script: Script,
    _tmp: tempfile::TempDir,
}

fn assemble(
    dir: &std::path::Path,
    requests: &RequestLog,
    script: Script,
    steerable: bool,
) -> EngineCore {
    start_timeout_for_tests();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Scripted {
        requests: requests.clone(),
        script,
        steerable,
    }));
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

fn fixture(script: impl Fn(usize) -> Vec<AgentEvent> + Send + Sync + 'static) -> Fixture {
    fixture_of(script, false)
}

fn fixture_of(
    script: impl Fn(usize) -> Vec<AgentEvent> + Send + Sync + 'static,
    steerable: bool,
) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("device-id"), DEVICE).unwrap();
    let requests = RequestLog::default();
    let script: Script = Arc::new(script);
    let core = assemble(&dir, &requests, script.clone(), steerable);
    core.workspace
        .create_space(SPACE, &core.device_id, "/tmp", None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some(SPACE), None, None, None)
        .unwrap();
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    Fixture {
        core,
        requests,
        dir,
        script,
        _tmp: tmp,
    }
}

impl Fixture {
    fn send(&self, prompt: &str, message_id: &str) {
        self.core
            .doc_host
            .queue_command(
                CHAT,
                SessionCommandPayload::Run {
                    request: run_request(prompt),
                    message_id: message_id.into(),
                },
            )
            .unwrap();
    }

    fn runs(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn prompt(&self, run: usize) -> String {
        self.requests.lock().unwrap()[run].prompt.clone()
    }

    fn retry(&self) -> Option<TurnRetry> {
        self.core
            .sessions
            .session_status(CHAT)?
            .last_turn_outcome?
            .retry
    }

    fn outcome(&self) -> Option<DoneStatus> {
        Some(
            self.core
                .sessions
                .session_status(CHAT)?
                .last_turn_outcome?
                .status,
        )
    }

    fn queued(&self) -> usize {
        let handle = self.core.doc_host.open(CHAT).unwrap();
        handle.doc().read_queue().unwrap().len()
    }

    fn entries(&self) -> Vec<SessionMessageEntry> {
        self.core
            .doc_host
            .open(CHAT)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .unwrap_or_default()
    }

    fn user_messages(&self) -> Vec<String> {
        self.entries()
            .into_iter()
            .filter(|entry| entry.role == MessageRole::User)
            .map(|entry| entry.id)
            .collect()
    }

    fn errors(&self) -> Vec<String> {
        self.entries()
            .iter()
            .flat_map(|entry| entry.parts.clone())
            .filter_map(|part| match part {
                MessagePart::Error { message, .. } => Some(message),
                _ => None,
            })
            .collect()
    }

    /// Send, and wait for the turn to end.
    async fn turn(&self, prompt: &str, message_id: &str) {
        let runs = self.runs();
        self.send(prompt, message_id);
        wait_for(|| self.runs() > runs, "the run").await;
        self.settle().await;
    }

    /// Wait for the session to have no turn in flight.
    async fn settle(&self) {
        wait_for(
            || !self.core.sessions.turn_in_flight(CHAT),
            "the turn to end",
        )
        .await;
        wait_for(
            || {
                let status = self.core.sessions.session_status(CHAT);
                status.is_some_and(|s| s.status != SessionStatus::Working)
            },
            "the status to land",
        )
        .await;
    }

    /// Act as of `at`, and let what that sends finish.
    async fn at(&self, at: DateTime<Utc>) {
        self.core.turn_retries.review(at).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.settle().await;
    }

    /// Act as if the retry were due.
    async fn when_due(&self) {
        self.at(Utc::now() + chrono::Duration::seconds(100)).await;
    }

    async fn done(self) {
        self.core.shutdown().await;
    }
}

async fn wait_for<F: FnMut() -> bool>(mut predicate: F, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn an_overloaded_provider_is_retried_and_the_turn_finishes() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    let retry = f.retry().expect("a retry is pending");
    assert_eq!(retry.state, TurnRetryState::Waiting);
    assert_eq!(retry.attempt, 1);
    let due = retry.due_at.unwrap() - Utc::now();
    assert!(
        due > chrono::Duration::seconds(8) && due <= chrono::Duration::seconds(10),
        "{due}"
    );
    // Not a failure to ring about while it waits.
    let row = f.core.sessions.session_status(CHAT).unwrap();
    assert!(row.retry_pending());
    assert_eq!(row.activity_status(), SessionStatus::Idle);

    // Not before it's due.
    f.at(Utc::now()).await;
    assert_eq!(f.runs(), 1);

    f.when_due().await;
    assert_eq!(f.runs(), 2);
    assert_eq!(f.retry(), None);
    assert_eq!(f.outcome(), Some(DoneStatus::Completed));
    // Nothing reached the provider, so the request itself goes again,
    // under the same message: the transcript gains no second copy.
    assert_eq!(f.prompt(1), "fix the build");
    assert_eq!(f.user_messages(), ["m-1"]);
    f.done().await;
}

#[tokio::test]
async fn a_turn_cut_off_midway_gets_halterios_continuation() {
    let f = fixture(|run| {
        if run == 0 {
            dropped_midway()
        } else {
            completed()
        }
    });
    f.turn("fix the build", "m-1").await;
    assert_eq!(f.retry().map(|r| r.state), Some(TurnRetryState::Waiting));
    f.when_due().await;
    assert_eq!(f.runs(), 2);
    let prompt = f.prompt(1);
    assert!(
        prompt.starts_with("(Sent by Halterio, not the user.)"),
        "{prompt}"
    );
    assert!(
        prompt.contains("the connection to the provider dropped"),
        "{prompt}"
    );
    assert!(prompt.contains("fix the build"), "{prompt}");
    assert_eq!(f.user_messages(), ["m-1"]);
    f.done().await;
}

#[tokio::test]
async fn retries_stop_after_three_and_the_failure_names_the_cause() {
    let f = fixture(|_| overloaded());
    f.turn("fix the build", "m-1").await;
    for attempt in 1..=3 {
        let retry = f.retry().unwrap();
        assert_eq!(
            (retry.state, retry.attempt),
            (TurnRetryState::Waiting, attempt)
        );
        f.when_due().await;
    }
    assert_eq!(f.runs(), 4, "the turn and three retries");
    let retry = f.retry().unwrap();
    assert_eq!((retry.state, retry.attempt), (TurnRetryState::GaveUp, 3));
    let row = f.core.sessions.session_status(CHAT).unwrap();
    assert_eq!(
        row.activity_status(),
        SessionStatus::Errored,
        "now it is a failure"
    );
    assert!(f.errors().iter().all(|error| error == OVERLOADED));
    f.when_due().await;
    assert_eq!(f.runs(), 4, "nothing more on its own");

    // Retry now starts a fresh round; Dismiss clears the row.
    assert!(
        f.core
            .turn_retries
            .act(CHAT, TurnRetryAction::RetryNow)
            .await
            .unwrap()
    );
    f.settle().await;
    assert_eq!(f.runs(), 5);
    assert_eq!(f.retry().map(|r| r.attempt), Some(1));
    assert!(
        f.core
            .turn_retries
            .act(CHAT, TurnRetryAction::Cancel)
            .await
            .unwrap()
    );
    assert_eq!(f.retry(), None);
    f.done().await;
}

#[tokio::test]
async fn a_message_from_the_person_ends_the_retry() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    assert!(f.retry().is_some());
    f.turn("never mind, do this", "m-2").await;
    assert_eq!(f.runs(), 2);
    assert_eq!(f.prompt(1), "never mind, do this");
    assert_eq!(f.retry(), None);
    f.when_due().await;
    assert_eq!(f.runs(), 2, "the old turn isn't retried");
    assert!(!f.core.turn_retries.keeps(CHAT));
    f.done().await;
}

#[tokio::test]
async fn stop_ends_a_pending_retry() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    assert!(f.retry().is_some());
    f.core.sessions.interrupt(CHAT).await.unwrap();
    assert_eq!(f.retry(), None);
    f.when_due().await;
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn cancel_leaves_the_failure_standing() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    assert!(
        f.core
            .turn_retries
            .act(CHAT, TurnRetryAction::Cancel)
            .await
            .unwrap()
    );
    assert_eq!(f.retry(), None);
    assert_eq!(f.outcome(), Some(DoneStatus::Errored));
    f.when_due().await;
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn the_queue_waits_behind_a_pending_retry() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "then update the changelog", Vec::new())
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.runs(), 1, "the queue doesn't overtake the retry");
    f.when_due().await;
    wait_for(|| f.runs() >= 3, "the queued message after the retry").await;
    assert_eq!(f.prompt(1), "fix the build");
    assert!(
        f.prompt(2).contains("then update the changelog"),
        "{}",
        f.prompt(2)
    );
    assert_eq!(f.queued(), 0);
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn switched_off_nothing_is_retried() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.core.workspace.set_turn_retry(false);
    f.turn("fix the build", "m-1").await;
    assert_eq!(f.retry(), None);
    assert_eq!(f.outcome(), Some(DoneStatus::Errored));
    f.done().await;
}

#[tokio::test]
async fn errors_that_are_not_transient_are_not_retried() {
    for error in [
        "Not logged in · Please run /login",
        "Claude usage limit reached — try again after the limit resets.",
        "The selected model isn't available.",
        "Claude exited unexpectedly (killed by signal 9)",
    ] {
        let f = fixture(move |_| vec![started(), done(DoneStatus::Errored, Some(error))]);
        f.turn("fix the build", "m-1").await;
        assert_eq!(f.retry(), None, "{error}");
        f.done().await;
    }
}

#[tokio::test]
async fn a_pending_retry_survives_a_restart() {
    let f = fixture(|run| if run == 0 { overloaded() } else { completed() });
    f.turn("fix the build", "m-1").await;
    assert!(f.retry().is_some());
    let Fixture {
        core,
        requests,
        dir,
        script,
        _tmp,
    } = f;
    core.shutdown().await;
    drop(core);
    let core = assemble(&dir, &requests, script.clone(), false);
    let f = Fixture {
        core,
        requests,
        dir,
        script,
        _tmp,
    };
    wait_for(|| f.retry().is_some(), "the retry back on the row").await;
    assert_eq!(f.retry().unwrap().state, TurnRetryState::Waiting);
    f.when_due().await;
    assert_eq!(f.runs(), 2);
    assert_eq!(f.retry(), None);
    assert_eq!(f.outcome(), Some(DoneStatus::Completed));
    f.done().await;
}

#[tokio::test]
async fn a_turn_that_never_starts_fails_after_the_start_timeout() {
    // The harness accepts the run and says nothing more.
    let f = fixture(|run| if run == 0 { vec![] } else { completed() });
    f.send("fix the build", "m-1");
    wait_for(|| f.runs() == 1, "the run").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while f.core.sessions.turn_in_flight(CHAT) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the turn never timed out"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f.settle().await;
    let row = f.core.sessions.session_status(CHAT).unwrap();
    assert_eq!(row.status, SessionStatus::Errored);
    assert!(
        f.errors()
            .iter()
            .any(|e| e.contains("didn’t start this turn within 5 minutes")),
        "{:?}",
        f.errors()
    );
    assert_eq!(
        f.retry(),
        None,
        "not retried: nothing says it would start now"
    );
    assert!(!f.core.sessions.has_run(CHAT), "the runtime is gone");
    // The next message runs as usual.
    f.turn("try again", "m-2").await;
    assert_eq!(f.outcome(), Some(DoneStatus::Completed));
    f.done().await;
}

#[tokio::test]
async fn a_quiet_turn_that_started_is_left_alone() {
    // Started, then silent: a long build.
    let f = fixture(|_| {
        vec![
            started(),
            AgentEvent::ReasoningDelta {
                text: String::new(),
            },
        ]
    });
    f.send("run the full test suite", "m-1");
    wait_for(|| f.runs() == 1, "the run").await;
    tokio::time::sleep(Duration::from_millis(3_000)).await;
    assert!(f.core.sessions.turn_in_flight(CHAT), "still running");
    f.core.sessions.interrupt(CHAT).await.unwrap();
    f.settle().await;
    assert!(f.errors().is_empty(), "{:?}", f.errors());
    f.done().await;
}

#[tokio::test]
async fn a_message_a_parked_runtime_never_starts_fails_after_the_start_timeout() {
    // The first turn completes and parks; the second never shows output.
    let f = fixture_of(|run| if run == 0 { completed() } else { vec![] }, true);
    f.turn("first", "m-1").await;
    assert!(f.core.sessions.has_run(CHAT), "parked between turns");
    f.send("second", "m-2");
    wait_for(|| f.runs() == 2, "the steer").await;
    wait_for(
        || {
            f.core
                .sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Errored)
        },
        "the start timeout",
    )
    .await;
    assert!(
        f.errors()
            .iter()
            .any(|e| e.contains("didn’t start this turn")),
        "{:?}",
        f.errors()
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.runs(), 2, "the stuck message isn't sent again on its own");
    assert!(!f.core.sessions.has_run(CHAT), "the runtime is gone");
    f.done().await;
}
