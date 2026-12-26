//! Resuming a turn after a plan limit (docs/design/quality-of-life.md, Q8),
//! against a scripted harness. Time is controlled by calling
//! `LimitResume::review` with the moment to act as of: every test's reset is
//! real time plus an hour, so the service's own wall-clock ticks stay out of
//! it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::stream::BoxStream;

use halterio_doc::{MessageRole, SessionCommandPayload, SessionMessageEntry};
use halterio_engine::registry::RunEnvironment;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::limit_resume::{LimitResumeAction, LimitWait, LimitWaitState};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};

const CHAT: &str = "chat-limit";
const OTHER_CHAT: &str = "chat-limit-other";
const DEVICE: &str = "dev-limit";
const SPACE: &str = "space-limit";
const LIMIT_TEXT: &str = "Claude 5-hour limit reached — the turn was blocked.";

type RequestLog = Arc<Mutex<Vec<RunRequest>>>;
type Script = Arc<dyn Fn(usize) -> Vec<AgentEvent> + Send + Sync>;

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

/// A turn refused outright, the way Claude's is: the words, the signal, the end.
fn limited(resets_at: Option<DateTime<Utc>>) -> Vec<AgentEvent> {
    vec![
        started(),
        AgentEvent::Error {
            message: LIMIT_TEXT.into(),
        },
        AgentEvent::LimitReached { resets_at },
        done(DoneStatus::Errored, None),
    ]
}

/// The same after some work on the turn.
fn limited_midway(resets_at: Option<DateTime<Utc>>) -> Vec<AgentEvent> {
    let mut events = limited(resets_at);
    events.insert(
        1,
        AgentEvent::TextDelta {
            text: "half an answer".into(),
        },
    );
    events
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
/// engine interrupts it, which ends it the way a Stop does. A steerable one
/// parks between turns, and plays the next script per message in its mailbox.
struct Scripted {
    requests: RequestLog,
    script: Script,
    steerable: bool,
    gate: Arc<Gate>,
}

/// Holds dispatch where the engine asks for the credential, between a resend
/// being claimed and its run existing, or refuses a run the way a device with
/// no login does.
#[derive(Default)]
struct Gate {
    armed: AtomicBool,
    reached: AtomicUsize,
    /// Dispatches let through so far, in the order they arrived.
    let_through: AtomicUsize,
    refuse: AtomicBool,
    /// Wakes a parked runtime into a turn nobody sent it.
    self_continue: tokio::sync::Notify,
}

impl Gate {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn release(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }

    /// Let the oldest dispatch still held through, and no other.
    fn release_one(&self) {
        self.let_through.fetch_add(1, Ordering::SeqCst);
    }

    fn reached(&self) -> usize {
        self.reached.load(Ordering::SeqCst)
    }

    async fn is_reached(&self) {
        wait_for(|| self.reached() > 0, "dispatch to reach the gate").await;
    }
}

#[async_trait]
impl RunEnvironment for Gate {
    async fn prepare(&self, _: HarnessId, _: &mut RunRequest) -> Result<(), String> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err("Sign in to run this agent.".into());
        }
        Ok(())
    }

    async fn credential(&self, _: HarnessId, _: Option<&std::path::Path>) -> Option<String> {
        if !self.armed.load(Ordering::SeqCst) {
            return None;
        }
        let ticket = self.reached.fetch_add(1, Ordering::SeqCst) + 1;
        while self.armed.load(Ordering::SeqCst) && self.let_through.load(Ordering::SeqCst) < ticket
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }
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
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let call = {
            let mut log = self.requests.lock().unwrap();
            log.push(request);
            log.len() - 1
        };
        let events = (self.script)(call);
        if self.steerable {
            return Ok(self.parking(events, controls));
        }
        let ends = events.iter().any(|e| matches!(e, AgentEvent::Done { .. }));
        let head = futures::stream::iter(events.into_iter().map(Ok));
        if ends {
            return Ok(head.boxed());
        }
        let interrupt = controls.interrupt.clone();
        let tail = futures::stream::once(async move {
            let _keep = controls;
            interrupt.cancelled().await;
            Ok(done(DoneStatus::Interrupted, None))
        });
        Ok(head.chain(tail).boxed())
    }
}

/// A runtime whose start never returns, which also ignores being stopped:
/// Codex's id, because only it starts idle.
struct StuckIdle;

#[async_trait]
impl Harness for StuckIdle {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn display_name(&self) -> &str {
        "Stuck"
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
    async fn start_idle(
        &self,
        _: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        futures::future::pending().await
    }
    async fn run(
        &self,
        _: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        futures::future::pending().await
    }
}

impl Scripted {
    fn parking(
        &self,
        events: Vec<AgentEvent>,
        mut controls: RunControls,
    ) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (requests, script) = (self.requests.clone(), self.script.clone());
        let gate = self.gate.clone();
        tokio::spawn(async move {
            for event in events {
                let _ = tx.send(Ok(event));
            }
            loop {
                let message = tokio::select! {
                    () = gate.self_continue.notified() => {
                        let _ = tx.send(Ok(AgentEvent::TextDelta {
                            text: "carrying on".into(),
                        }));
                        continue;
                    }
                    message = controls.steering.recv() => message,
                };
                let Some(message) = message else {
                    return;
                };
                let call = {
                    let mut log = requests.lock().unwrap();
                    let mut request = run_request(&message.prompt);
                    request.attachments = message.attachments;
                    log.push(request);
                    log.len() - 1
                };
                let _ = tx.send(Ok(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                }));
                for event in script(call) {
                    let _ = tx.send(Ok(event));
                }
            }
        });
        futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) })
            .boxed()
    }
}

struct Fixture {
    core: EngineCore,
    requests: RequestLog,
    gate: Arc<Gate>,
    dir: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

fn assemble(
    dir: &std::path::Path,
    requests: &RequestLog,
    gate: &Arc<Gate>,
    script: Script,
    steerable: bool,
) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Scripted {
        requests: requests.clone(),
        script,
        steerable,
        gate: gate.clone(),
    }));
    registry.register(Arc::new(StuckIdle));
    registry.set_run_environment(gate.clone());
    EngineCore::assemble(dir, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

fn data_dir(tmp: &tempfile::TempDir) -> std::path::PathBuf {
    let dir = tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("device-id"), DEVICE).unwrap();
    dir
}

/// An engine whose `n`th run plays `script(n)`, with the chat in place and
/// usage that has no reset time to give.
fn fixture(script: impl Fn(usize) -> Vec<AgentEvent> + Send + Sync + 'static) -> Fixture {
    fixture_of(script, false)
}

fn fixture_of(
    script: impl Fn(usize) -> Vec<AgentEvent> + Send + Sync + 'static,
    steerable: bool,
) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let dir = data_dir(&tmp);
    let requests = RequestLog::default();
    let gate = Arc::new(Gate::default());
    let core = assemble(&dir, &requests, &gate, Arc::new(script), steerable);
    no_usage(&core);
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
        gate,
        dir,
        _tmp: tmp,
    }
}

fn no_usage(core: &EngineCore) {
    core.limit_resume
        .set_reset_lookup(Arc::new(|_| Box::pin(async { None })));
}

impl Fixture {
    fn send(&self, prompt: &str, message_id: &str) {
        self.send_to(CHAT, prompt, message_id);
    }

    fn send_to(&self, chat: &str, prompt: &str, message_id: &str) {
        self.core
            .doc_host
            .queue_command(
                chat,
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

    fn wait(&self) -> Option<LimitWait> {
        self.wait_in(CHAT)
    }

    fn wait_in(&self, chat: &str) -> Option<LimitWait> {
        self.core
            .sessions
            .session_status(chat)?
            .last_turn_outcome?
            .limit
    }

    fn queued(&self) -> usize {
        let handle = self.core.doc_host.open(CHAT).unwrap();
        handle.doc().read_queue().unwrap().len()
    }

    /// Act as of `at` from a task of its own, for a send the gate holds.
    fn review_in_background(&self, at: DateTime<Utc>) -> tokio::task::JoinHandle<()> {
        let service = self.core.limit_resume.clone();
        tokio::spawn(async move { service.review(at, false).await })
    }

    fn user_messages(&self) -> Vec<String> {
        self.entries()
            .into_iter()
            .filter(|entry| entry.role == MessageRole::User)
            .map(|entry| entry.id)
            .collect()
    }

    fn entries(&self) -> Vec<SessionMessageEntry> {
        self.core
            .doc_host
            .open(CHAT)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .unwrap_or_default()
    }

    /// Send, and wait for the limit to stop the turn.
    async fn stopped(&self, prompt: &str, message_id: &str) {
        let runs = self.runs();
        self.send(prompt, message_id);
        wait_for(|| self.runs() > runs, "the run").await;
        self.settle().await;
    }

    /// Wait for the chat to have no turn in flight.
    async fn settle(&self) {
        wait_for(|| !self.core.sessions.has_run(CHAT), "the run to end").await;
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
        self.core.limit_resume.review(at, false).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.settle().await;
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

fn in_an_hour() -> DateTime<Utc> {
    Utc::now() + chrono::Duration::hours(1)
}

fn waiting(resets_at: DateTime<Utc>) -> Option<LimitWait> {
    Some(LimitWait {
        resets_at: Some(resets_at),
        state: LimitWaitState::Waiting,
    })
}

fn after(at: DateTime<Utc>) -> DateTime<Utc> {
    at + chrono::Duration::minutes(1)
}

#[tokio::test]
async fn a_stopped_turn_goes_out_again_at_the_reset() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert_eq!(f.wait(), waiting(reset));

    // Not before it, and not on the second: the clocks differ.
    f.at(reset - chrono::Duration::minutes(1)).await;
    f.at(reset).await;
    assert_eq!(f.runs(), 1);
    assert_eq!(f.wait(), waiting(reset));

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    assert_eq!(f.wait(), None);
    // Nothing reached the provider, so the request itself goes again.
    assert_eq!(f.prompt(1), "fix the build");
    // Under the same message: the transcript gains no second copy.
    assert_eq!(f.user_messages(), ["m-1"]);
    f.done().await;
}

#[tokio::test]
async fn a_turn_that_got_somewhere_gets_a_nudge_instead() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited_midway(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    let prompt = f.prompt(1);
    assert!(prompt.contains("Continue where you left off"), "{prompt}");
    assert!(prompt.contains("fix the build"), "{prompt}");
    assert_eq!(f.user_messages(), ["m-1"]);
    f.done().await;
}

#[tokio::test]
async fn cancel_ends_the_wait_and_nothing_goes_out() {
    let reset = in_an_hour();
    let f = fixture(move |_| limited(Some(reset)));
    f.stopped("fix the build", "m-1").await;
    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::Cancel)
        .await;
    assert!(applied.unwrap());
    assert_eq!(f.wait(), None);

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn resume_now_goes_out_before_the_reset() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() == 2, "the resume").await;
    f.settle().await;
    assert_eq!(f.wait(), None);

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2, "the reset passing changes nothing now");
    f.done().await;
}

#[tokio::test]
async fn a_person_stopping_the_turn_never_resumes() {
    let reset = in_an_hour();
    // The limit lands while the Stop is on its way: held open, then stopped.
    let f = fixture(move |_| {
        vec![
            started(),
            AgentEvent::Error {
                message: LIMIT_TEXT.into(),
            },
            AgentEvent::LimitReached {
                resets_at: Some(reset),
            },
        ]
    });
    f.send("fix the build", "m-1");
    wait_for(|| f.runs() == 1 && f.core.sessions.has_run(CHAT), "the run").await;
    wait_for(|| !f.entries().is_empty(), "the message").await;
    f.core.sessions.interrupt(CHAT).await.unwrap();
    f.settle().await;
    assert_eq!(f.wait(), None);

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn resumes_stop_after_three_in_a_row_and_a_person_can_start_again() {
    let f = fixture(|run| {
        let reset = Utc::now() + chrono::Duration::hours(run as i64 + 1);
        limited(Some(reset))
    });
    f.stopped("fix the build", "m-1").await;
    for resumes in 1..=3 {
        let at = f.wait().unwrap().resets_at.unwrap();
        assert_eq!(f.wait().unwrap().state, LimitWaitState::Waiting);
        f.at(after(at)).await;
        assert_eq!(f.runs(), resumes + 1);
    }
    let wait = f.wait().unwrap();
    assert_eq!(wait.state, LimitWaitState::GaveUp);

    // However long it goes on, that was the last one.
    f.at(after(wait.resets_at.unwrap())).await;
    assert_eq!(f.runs(), 4);

    // A person's click is a new start: the limit may be gone by now.
    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() == 5, "the manual resume").await;
    f.settle().await;
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Waiting);
    assert_eq!(f.user_messages(), ["m-1"]);
    f.done().await;
}

#[tokio::test]
async fn a_completed_resume_clears_the_count() {
    let f = fixture(|run| match run {
        0 | 1 | 3 => limited(Some(Utc::now() + chrono::Duration::hours(1))),
        _ => completed(),
    });
    f.stopped("first", "m-1").await;
    let at = f.wait().unwrap().resets_at.unwrap();
    f.at(after(at)).await;
    let at = f.wait().unwrap().resets_at.unwrap();
    f.at(after(at)).await;
    assert_eq!(f.runs(), 3);
    assert_eq!(f.wait(), None);

    f.stopped("second", "m-2").await;
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Waiting);
    f.done().await;
}

#[tokio::test]
async fn a_restart_keeps_the_wait_and_resumes_at_the_reset() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.core.shutdown().await;

    let Fixture {
        core,
        requests,
        gate,
        dir,
        _tmp,
    } = f;
    drop(core);
    let core = assemble(
        &dir,
        &requests,
        &gate,
        Arc::new(|run| if run == 0 { vec![] } else { completed() }),
        false,
    );
    no_usage(&core);
    let f = Fixture {
        core,
        requests,
        gate,
        dir,
        _tmp,
    };
    assert_eq!(f.wait(), waiting(reset));
    f.at(reset).await;
    assert_eq!(f.runs(), 1);

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    assert_eq!(f.prompt(1), "fix the build");
    f.done().await;
}

#[tokio::test]
async fn a_reset_long_past_waits_for_the_person() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;

    // Off, or asleep, through the reset and well beyond it.
    f.at(reset + chrono::Duration::hours(13)).await;
    assert_eq!(f.runs(), 1);
    let wait = f.wait().unwrap();
    assert_eq!(wait.state, LimitWaitState::Overdue);
    assert_eq!(wait.resets_at, Some(reset));

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() == 2, "the manual resume").await;
    f.settle().await;
    assert_eq!(f.wait(), None);
    f.done().await;
}

#[tokio::test]
async fn sleeping_through_the_reset_resumes_on_waking() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.at(reset + chrono::Duration::hours(6)).await;
    assert_eq!(f.runs(), 2);
    f.done().await;
}

#[tokio::test]
async fn a_new_message_takes_over_from_the_wait() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.stopped("do this instead", "m-2").await;
    assert_eq!(f.wait(), None);
    assert_eq!(f.prompt(1), "do this instead");

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2, "the stopped message stays stopped");
    f.done().await;
}

#[tokio::test]
async fn a_new_message_ends_the_wait_as_it_starts_not_when_it_finishes() {
    let reset = in_an_hour();
    // The new turn stays open, so nothing but its start can have ended the wait.
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            vec![started()]
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert!(f.core.limit_resume.keeps(CHAT));

    f.send("do this instead", "m-2");
    wait_for(
        || f.runs() == 2 && f.core.sessions.has_run(CHAT),
        "the new turn",
    )
    .await;
    assert!(!f.core.limit_resume.keeps(CHAT));
    assert_eq!(f.wait(), None);

    f.core.sessions.interrupt(CHAT).await.unwrap();
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn the_queue_waits_behind_the_stopped_turn() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "second", Vec::new())
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.runs(), 1, "sent now it would only hit the limit");

    f.at(after(reset)).await;
    wait_for(|| f.runs() == 3, "the queue behind the resume").await;
    assert_eq!(f.prompt(1), "first");
    assert!(f.prompt(2).contains("second"), "{}", f.prompt(2));
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn cancelling_lets_the_queue_go() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "second", Vec::new())
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.runs(), 1);

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::Cancel)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() == 2, "the queue").await;
    assert!(f.prompt(1).contains("second"), "{}", f.prompt(1));
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn settling_ends_the_wait_and_snoozing_does_not() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run % 2 == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    let far = (reset + chrono::Duration::days(3)).timestamp_millis();
    f.core.workspace.set_chat_snooze(CHAT, Some(far)).unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2, "a snooze hides the row, not the work");

    f.stopped("again", "m-2").await;
    assert!(f.wait().is_some());
    f.core.workspace.set_chat_archived(CHAT, true).unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 3);
    assert_eq!(f.wait(), None);
    f.done().await;
}

#[tokio::test]
async fn the_switches_keep_a_stop_from_waiting_and_end_a_wait() {
    let reset = in_an_hour();
    let f = fixture(move |_| limited(Some(reset)));
    f.core.workspace.set_limit_resume(false);
    f.stopped("off for everyone", "m-1").await;
    assert_eq!(f.wait(), None);

    f.core.workspace.set_chat_limit_resume(CHAT, true).unwrap();
    f.stopped("on for this chat", "m-2").await;
    assert_eq!(f.wait(), waiting(reset));

    f.core.workspace.set_chat_limit_resume(CHAT, false).unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.wait(), None);
    assert_eq!(f.runs(), 2);
    f.done().await;
}

#[tokio::test]
async fn no_reset_time_shows_none_and_waits_for_the_person() {
    // A harness with words for the limit and nothing else: opencode, Pi, ACP.
    let f = fixture(|run| {
        if run == 0 {
            vec![
                started(),
                done(DoneStatus::Errored, Some("429 Too Many Requests")),
            ]
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    let wait = f.wait().unwrap();
    assert_eq!(wait.state, LimitWaitState::NoResetTime);
    assert_eq!(wait.resets_at, None);

    let far = Utc::now() + chrono::Duration::days(9);
    f.at(far).await;
    assert_eq!(f.runs(), 1);
    assert_eq!(f.wait().unwrap().resets_at, None);

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() == 2, "the manual resume").await;
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn the_accounts_usage_can_give_the_time_the_harness_did_not() {
    let reset = in_an_hour();
    let f = fixture(|run| if run == 0 { limited(None) } else { completed() });
    f.core
        .limit_resume
        .set_reset_lookup(Arc::new(move |harness| {
            assert_eq!(harness, HarnessId::Mock);
            Box::pin(async move { Some(reset) })
        }));
    f.stopped("fix the build", "m-1").await;
    f.at(Utc::now()).await;
    assert_eq!(f.wait(), waiting(reset));

    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    f.done().await;
}

#[tokio::test]
async fn a_turn_a_limit_did_not_stop_is_left_alone() {
    let f = fixture(|run| match run {
        // Words about a limit in a turn that went on to finish.
        0 => vec![
            started(),
            AgentEvent::Error {
                message: "Image generation usage limit exceeded".into(),
            },
            AgentEvent::TextDelta {
                text: "here's the rest".into(),
            },
            done(DoneStatus::Completed, None),
        ],
        // A signal the turn outlived.
        1 => vec![
            started(),
            AgentEvent::LimitReached { resets_at: None },
            AgentEvent::TextDelta {
                text: "carried on".into(),
            },
            done(DoneStatus::Completed, None),
        ],
        _ => vec![started(), done(DoneStatus::Errored, Some("boom"))],
    });
    for (ix, prompt) in ["one", "two", "three"].into_iter().enumerate() {
        f.stopped(prompt, &format!("m-{ix}")).await;
        assert_eq!(f.wait(), None, "{prompt}");
    }
    f.done().await;
}

// ── Review findings 1 to 4: what happens between a resend being claimed and
// its run existing, and what a resend carries.

async fn a_change_during_the_send_keeps_the_turn_from_running(change: impl FnOnce(&EngineCore)) {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let review = f.review_in_background(after(reset));
    f.gate.is_reached().await;

    change(&f.core);
    f.gate.release();
    review.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 1, "the turn must not go out");
    assert_eq!(f.wait(), None);
    assert!(!f.core.limit_resume.keeps(CHAT));
    f.done().await;
}

#[tokio::test]
async fn a_cancel_during_the_send_means_no_turn_runs() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let review = f.review_in_background(after(reset));
    f.gate.is_reached().await;

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::Cancel)
        .await;
    assert!(applied.unwrap(), "nothing has started, so Cancel applies");
    f.gate.release();
    review.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 1, "applied means no turn runs");
    assert_eq!(f.wait(), None);
    f.done().await;
}

#[tokio::test]
async fn settling_during_the_send_keeps_the_turn_from_running() {
    a_change_during_the_send_keeps_the_turn_from_running(|core| {
        core.workspace.set_chat_archived(CHAT, true).unwrap();
    })
    .await;
}

#[tokio::test]
async fn turning_it_off_during_the_send_keeps_the_turn_from_running() {
    a_change_during_the_send_keeps_the_turn_from_running(|core| {
        core.workspace.set_chat_limit_resume(CHAT, false).unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_stop_during_the_send_keeps_the_turn_from_running() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let review = f.review_in_background(after(reset));
    f.gate.is_reached().await;

    f.core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    wait_for(
        || !f.core.limit_resume.keeps(CHAT),
        "the Stop to reach the wait",
    )
    .await;
    f.gate.release();
    review.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 1, "a Stop ends what hasn't started too");
    f.done().await;
}

#[tokio::test]
async fn a_stop_ends_a_wait_nothing_has_started_for() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    wait_for(|| f.wait().is_none(), "the Stop to end the wait").await;
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn a_cancel_after_the_turn_started_says_it_did_nothing() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            vec![started()]
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.core.limit_resume.review(after(reset), false).await;
    wait_for(|| f.runs() == 2, "the resend").await;

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::Cancel)
        .await;
    assert!(
        !applied.unwrap(),
        "the turn is running: this is a Stop's job"
    );
    f.core.sessions.interrupt(CHAT).await.unwrap();
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn quitting_during_the_send_sends_nothing_and_keeps_the_waits() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run < 2 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.core
        .workspace
        .create_chat(OTHER_CHAT, Some(SPACE), None, None, None)
        .unwrap();
    f.core
        .workspace
        .rename_chat(OTHER_CHAT, "Pre-titled")
        .unwrap();
    f.send_to(CHAT, "one", "m-1");
    wait_for(|| f.wait_in(CHAT).is_some(), "the first stop").await;
    f.send_to(OTHER_CHAT, "two", "m-2");
    wait_for(|| f.wait_in(OTHER_CHAT).is_some(), "the second stop").await;

    f.gate.arm();
    let review = f.review_in_background(after(reset));
    f.gate.is_reached().await;
    f.core.shutdown().await;
    f.gate.release();
    review.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 2, "nothing starts during a quit");
    assert_eq!(f.gate.reached(), 1, "the review stopped at the shutdown");

    let Fixture {
        core,
        requests,
        gate,
        dir,
        _tmp,
    } = f;
    drop(core);
    let core = assemble(&dir, &requests, &gate, Arc::new(|_| completed()), false);
    no_usage(&core);
    let f = Fixture {
        core,
        requests,
        gate,
        dir,
        _tmp,
    };
    assert_eq!(f.wait_in(CHAT), waiting(reset), "the next boot picks it up");
    assert_eq!(f.wait_in(OTHER_CHAT), waiting(reset));
    f.done().await;
}

#[tokio::test]
async fn a_cloud_quiesce_holds_a_resend_back() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.core.doc_host.quiesce_for_sleep().await.unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1, "the machine is about to stop");
    assert_eq!(f.wait(), waiting(reset));

    f.core.doc_host.lift_quiesce();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    f.done().await;
}

#[tokio::test]
async fn a_new_message_keeps_the_queue_back_until_its_own_run_exists() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.queued(), 1);

    f.gate.arm();
    f.send("instead", "m-2");
    f.gate.is_reached().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        f.queued(),
        1,
        "the queue goes after this turn, not before it"
    );
    assert_eq!(f.gate.reached(), 1, "only one dispatch under way");

    f.gate.release();
    wait_for(|| f.runs() == 3, "both messages").await;
    assert_eq!(f.prompt(1), "instead");
    assert!(f.prompt(2).contains("queued"), "{}", f.prompt(2));
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn a_resend_carries_its_own_images_not_the_last_fresh_runs() {
    let reset = in_an_hour();
    let f = fixture_of(
        move |run| match run {
            0 => completed(),
            1 => limited(Some(reset)),
            _ => completed(),
        },
        true,
    );
    let images = tempfile::tempdir().unwrap();
    let image = |name: &str| {
        let path = images.path().join(name);
        std::fs::write(&path, b"png").unwrap();
        path.display().to_string()
    };
    let (first, second) = (image("first.png"), image("second.png"));
    let send = |prompt: &str, image: &str| {
        let mut request = run_request(prompt);
        request.attachments = vec![image.to_owned()];
        request
    };
    f.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            send("look at this", &first),
            Some("m-1".into()),
        )
        .await
        .unwrap();
    let idle = || {
        f.core.sessions.session_status(CHAT).is_some_and(|session| {
            session
                .last_turn_outcome
                .is_some_and(|outcome| outcome.status == DoneStatus::Completed)
        })
    };
    wait_for(idle, "the first turn to park").await;

    // Warm, through the mailbox: this never reaches `last_request`.
    f.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            send("and this", &second),
            Some("m-2".into()),
        )
        .await
        .unwrap();
    wait_for(|| f.wait().is_some(), "the limit").await;
    f.settle().await;

    // Not `at`: this harness parks after the turn instead of ending the run.
    f.core.limit_resume.review(after(reset), false).await;
    wait_for(|| f.runs() == 3, "the resend").await;
    let resent = f.requests.lock().unwrap()[2].clone();
    assert_eq!(resent.prompt, "and this");
    assert_eq!(resent.attachments, [second]);
    f.done().await;
}

#[tokio::test]
async fn a_resend_whose_image_is_gone_says_so_rather_than_going_without() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    let images = tempfile::tempdir().unwrap();
    let image = images.path().join("shot.png");
    std::fs::write(&image, b"png").unwrap();
    let mut request = run_request("look at this");
    request.attachments = vec![image.display().to_string()];
    f.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request, Some("m-1".into()))
        .await
        .unwrap();
    wait_for(|| f.wait().is_some(), "the limit").await;
    f.settle().await;

    std::fs::remove_file(&image).unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1, "not without the picture");
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    f.done().await;
}

/// A quit that has already looked for runs to stop would never find this one:
/// `sessions.shutdown()` alone, with the rest of the engine still up.
#[tokio::test]
async fn a_resend_arriving_after_the_shutdown_looked_for_runs_never_starts() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let review = f.review_in_background(after(reset));
    f.gate.is_reached().await;

    f.core.sessions.shutdown().await;
    f.gate.release();
    review.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 1);
    assert_eq!(f.wait(), waiting(reset), "still there for the next boot");
    f.done().await;
}

/// The same race as a signal-named limit's, where the words alone wouldn't
/// hold the queue. Any chat's status change wakes the drain, so another chat's
/// turn ending is enough to reach it during the window.
#[tokio::test]
async fn a_new_message_holds_back_a_row_queued_behind_a_text_only_stop() {
    let f = fixture(|run| match run {
        0 => vec![
            started(),
            done(DoneStatus::Errored, Some("429 Too Many Requests")),
        ],
        1 => vec![started()],
        _ => completed(),
    });
    f.stopped("first", "m-1").await;
    f.core
        .workspace
        .create_chat(OTHER_CHAT, Some(SPACE), None, None, None)
        .unwrap();
    f.core
        .workspace
        .rename_chat(OTHER_CHAT, "Pre-titled")
        .unwrap();
    f.send_to(OTHER_CHAT, "elsewhere", "m-other");
    wait_for(|| f.core.sessions.has_run(OTHER_CHAT), "the other turn").await;

    f.gate.arm();
    f.send("instead", "m-2");
    f.gate.is_reached().await;
    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    f.core.sessions.interrupt(OTHER_CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.queued(), 1, "the queue goes after this turn");
    assert_eq!(f.gate.reached(), 1);

    f.gate.release();
    wait_for(|| f.runs() == 4, "both messages").await;
    assert_eq!(f.prompt(2), "instead");
    assert!(f.prompt(3).contains("queued"), "{}", f.prompt(3));
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn a_resend_that_cannot_start_says_so_and_lets_the_queue_go() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    f.gate.refuse.store(true, Ordering::SeqCst);
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1, "the harness never ran");

    // Past the time a start can take, with nothing running.
    f.core
        .limit_resume
        .review(after(reset) + chrono::Duration::minutes(3), false)
        .await;
    let wait = f.wait().expect("the strip says what happened");
    assert_eq!(wait.state, LimitWaitState::Failed);

    // And there's a way out: the person can try again.
    f.gate.refuse.store(false, Ordering::SeqCst);
    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(applied.unwrap());
    wait_for(|| f.runs() >= 2, "the manual resume").await;
    wait_for(|| f.runs() == 3, "the queue behind it").await;
    f.settle().await;
    f.done().await;
}

// ── Findings 5 to 10.

struct NoToken;

#[async_trait]
impl halterio_rpc::TokenSource for NoToken {
    async fn token(&self) -> Result<String, halterio_rpc::TokenError> {
        Ok("test".into())
    }
}

/// A device on an account whose replica hasn't heard anything, because
/// nothing answers at this address.
fn offline_fixture(script: impl Fn(usize) -> Vec<AgentEvent> + Send + Sync + 'static) -> Fixture {
    let requests = RequestLog::default();
    let tmp = tempfile::tempdir().unwrap();
    let dir = data_dir(&tmp);
    let gate = Arc::new(Gate::default());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Scripted {
        requests: requests.clone(),
        script: Arc::new(script),
        steerable: false,
        gate: gate.clone(),
    }));
    let edge = halterio_engine::doc_host::EdgeConfig::new(
        "http://127.0.0.1:9",
        Arc::new(NoToken) as Arc<dyn halterio_rpc::TokenSource>,
    );
    let core = EngineCore::assemble(&dir, Arc::new(registry), HarnessId::Mock, Some(edge))
        .expect("engine core assembles");
    no_usage(&core);
    assert!(!core.workspace.in_sync());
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
        gate,
        dir,
        _tmp: tmp,
    }
}

#[tokio::test]
async fn nothing_goes_out_before_the_replica_has_heard_the_account() {
    let reset = in_an_hour();
    let f = offline_fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert_eq!(f.wait(), waiting(reset));

    f.at(after(reset)).await;
    assert_eq!(
        f.runs(),
        1,
        "a settle from another device could be on its way"
    );
    assert_eq!(
        f.wait(),
        waiting(reset),
        "the wait stands until it can tell"
    );
    f.done().await;
}

/// Offline is why it can't go, but the strip still owes the truth: "Resuming…"
/// for a turn that isn't, for however long the edge is down.
#[tokio::test]
async fn a_device_that_cant_reach_the_edge_still_says_it_didnt_resume() {
    let reset = in_an_hour();
    let f = offline_fixture(move |_| limited(Some(reset)));
    f.stopped("fix the build", "m-1").await;
    f.at(reset + chrono::Duration::hours(13)).await;
    assert_eq!(f.runs(), 1);
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Overdue);
    f.done().await;
}

#[tokio::test]
async fn the_resend_runs_on_the_settings_of_now() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert_eq!(
        f.requests.lock().unwrap()[0].sandbox,
        SandboxLevel::WorkspaceWrite
    );

    // Tightened during the wait, with the old request still in memory.
    f.core
        .workspace
        .set_chat_config(
            CHAT,
            &halterio_proto::ChatConfig {
                account: None,
                harness: HarnessId::Mock,
                model: Some("mock-2".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::ReadOnly,
            },
        )
        .unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 2);
    let resent = f.requests.lock().unwrap()[1].clone();
    assert_eq!(resent.sandbox, SandboxLevel::ReadOnly);
    assert_eq!(resent.model.as_deref(), Some("mock-2"));
    f.done().await;
}

#[tokio::test]
async fn a_crash_that_mentions_a_quota_is_no_limit() {
    let f = fixture(|run| {
        if run == 0 {
            let crash = "claude exited unexpectedly (exit code 1): disk quota exceeded";
            vec![started(), done(DoneStatus::Errored, Some(crash))]
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert_eq!(f.wait(), None);
    assert!(!f.core.limit_resume.keeps(CHAT));
    f.done().await;
}

#[tokio::test]
async fn words_that_match_by_accident_leave_the_queue_free() {
    let f = fixture(|run| {
        if run == 0 {
            let words = "Giving up after 8 provider retries: rate limit. Try again.";
            vec![started(), done(DoneStatus::Errored, Some(words))]
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    assert_eq!(f.wait().unwrap().state, LimitWaitState::NoResetTime);

    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    wait_for(|| f.runs() == 2, "the queue to go").await;
    assert!(f.prompt(1).contains("queued"), "{}", f.prompt(1));
    f.settle().await;
    assert_eq!(f.wait(), None, "the new turn took over");
    f.done().await;
}

/// The Stop goes out the moment the turn's `Done` is published: past the
/// point the run loop reads a Stop's mark, and before the wait is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_as_the_limit_lands_still_wins() {
    let reset = in_an_hour();
    let f = fixture(move |_| limited(Some(reset)));
    for round in 0..12 {
        let (_, mut events) = f.core.sessions.subscribe(CHAT, u64::MAX).unwrap();
        let sessions = f.core.sessions.clone();
        let stopper = tokio::spawn(async move {
            while let Ok(journaled) = events.recv().await {
                if matches!(journaled.event, AgentEvent::Done { .. }) {
                    let _ = sessions.interrupt(CHAT).await;
                    return;
                }
            }
        });
        f.send("fix the build", &format!("m-{round}"));
        stopper.await.unwrap();
        f.settle().await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(f.wait(), None, "round {round}: a Stop is never undone");
        assert!(!f.core.limit_resume.keeps(CHAT), "round {round}");
    }
    f.done().await;
}

// ── Second review: what's left when a send goes wrong partway.

/// The same turn in no provider session: nothing to resume, so no nudge.
fn sessionless(mut events: Vec<AgentEvent>) -> Vec<AgentEvent> {
    events[0] = AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: String::new(),
        assistant_message_id: "a-1".into(),
    };
    *events.last_mut().unwrap() = AgentEvent::Done {
        status: DoneStatus::Errored,
        result: None,
        error: None,
        session_id: None,
    };
    events
}

fn with_image(prompt: &str, image: &std::path::Path) -> RunRequest {
    let mut request = run_request(prompt);
    request.attachments = vec![image.display().to_string()];
    request
}

/// The RPC handler's task, aborted when a Direct Link drops, is what this is.
#[tokio::test]
async fn a_send_abandoned_partway_lets_go_of_the_queue() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.queued(), 1);

    f.gate.arm();
    let sessions = f.core.sessions.clone();
    let send = tokio::spawn(async move {
        let request = run_request("instead");
        sessions
            .dispatch(CHAT, HarnessId::Mock, request, Some("m-2".into()))
            .await
    });
    f.gate.is_reached().await;
    send.abort();
    assert!(send.await.unwrap_err().is_cancelled());
    f.gate.release();

    wait_for(|| !f.core.limit_resume.keeps(CHAT), "the hold to go").await;
    wait_for(|| f.runs() == 2, "the queue").await;
    assert!(f.prompt(1).contains("queued"), "{}", f.prompt(1));
    f.settle().await;
    f.done().await;
}

#[tokio::test]
async fn a_send_that_comes_back_late_leaves_couldnt_resume_showing() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let late = f.review_in_background(after(reset));
    f.gate.is_reached().await;

    let later = after(reset) + chrono::Duration::minutes(3);
    f.core.limit_resume.review(later, false).await;
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);

    f.gate.release();
    late.await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(f.runs(), 1, "the late send is no longer the one");
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    f.done().await;
}

#[tokio::test]
async fn a_second_claim_runs_once_and_the_late_one_stands_down() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let late = f.review_in_background(after(reset));
    f.gate.is_reached().await;
    let later = after(reset) + chrono::Duration::minutes(3);
    f.core.limit_resume.review(later, false).await;

    // The person sees Couldn't resume, and clicks.
    let service = f.core.limit_resume.clone();
    let click = tokio::spawn(async move { service.act(CHAT, LimitResumeAction::ResumeNow).await });
    wait_for(|| f.gate.reached() == 2, "the second send").await;

    // The late one first: it has the older claim, and has to stand down.
    f.gate.release_one();
    late.await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.runs(), 1, "the late send must not start");

    f.gate.release();
    assert!(click.await.unwrap().unwrap(), "the click is the live claim");
    wait_for(|| f.runs() >= 2, "the resend").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.runs(), 2, "delivered once");
    f.settle().await;
    assert_eq!(f.wait(), None);
    f.done().await;
}

#[tokio::test]
async fn a_stale_resume_now_leaves_a_live_turn_alone() {
    let reset = in_an_hour();
    // Ends `Completed`, so the runtime parks with the wait up.
    let f = fixture_of(
        move |_| {
            vec![
                started(),
                AgentEvent::LimitReached {
                    resets_at: Some(reset),
                },
                done(DoneStatus::Completed, None),
            ]
        },
        true,
    );
    f.send("fix the build", "m-1");
    wait_for(|| f.wait().is_some(), "the limit").await;
    assert!(f.core.sessions.has_run(CHAT));

    // Past the gate that tells a tail flush from a turn of its own.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    f.gate.self_continue.notify_one();
    wait_for(
        || f.core.sessions.turn_in_flight(CHAT),
        "the turn nobody sent",
    )
    .await;

    let applied = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(!applied.unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(f.core.sessions.has_run(CHAT), "no Stop was asked for");
    assert!(f.core.sessions.turn_in_flight(CHAT));
    assert_eq!(f.runs(), 1);
    f.done().await;
}

#[tokio::test]
async fn a_runtime_that_wont_stop_says_couldnt_resume() {
    let reset = in_an_hour();
    let f = fixture(move |_| limited(Some(reset)));
    f.stopped("fix the build", "m-1").await;
    let sessions = f.core.sessions.clone();
    let stuck = tokio::spawn(async move { sessions.start_idle(CHAT, run_request("")).await });
    wait_for(|| f.core.sessions.has_run(CHAT), "the stuck runtime").await;

    let resumed = f
        .core
        .limit_resume
        .act(CHAT, LimitResumeAction::ResumeNow)
        .await;
    assert!(resumed.is_err(), "{resumed:?}");
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    assert_eq!(f.runs(), 1);
    stuck.abort();
    f.done().await;
}

#[tokio::test]
async fn a_nudge_that_falls_back_with_its_image_gone_says_so() {
    let reset = in_an_hour();
    // Work on the turn, in no session: nothing to resume, so no nudge.
    let f = fixture(move |run| {
        if run == 0 {
            sessionless(limited_midway(Some(reset)))
        } else {
            completed()
        }
    });
    let images = tempfile::tempdir().unwrap();
    let image = images.path().join("shot.png");
    std::fs::write(&image, b"png").unwrap();
    let request = with_image("look at this", &image);
    f.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request, Some("m-1".into()))
        .await
        .unwrap();
    wait_for(|| f.wait().is_some(), "the limit").await;
    f.settle().await;

    std::fs::remove_file(&image).unwrap();
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1, "not without the picture");
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    f.done().await;
}

#[tokio::test]
async fn a_provider_refusing_the_session_with_the_image_gone_says_so() {
    let reset = in_an_hour();
    let f = fixture(move |run| match run {
        0 => limited_midway(Some(reset)),
        1 => vec![done(
            DoneStatus::Errored,
            Some("No conversation found with session ID hs-1"),
        )],
        _ => completed(),
    });
    let images = tempfile::tempdir().unwrap();
    let image = images.path().join("shot.png");
    std::fs::write(&image, b"png").unwrap();
    let request = with_image("look at this", &image);
    f.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request, Some("m-1".into()))
        .await
        .unwrap();
    wait_for(|| f.wait().is_some(), "the limit").await;
    f.settle().await;

    std::fs::remove_file(&image).unwrap();
    f.at(after(reset)).await;
    assert!(f.prompt(1).contains("Continue where you left off"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    f.settle().await;
    assert_eq!(f.runs(), 2, "the retry would have gone without the picture");
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    f.done().await;
}

/// A send the RPC's task took down with it. Nothing runs, and the sweep that
/// covers every other way a resend fails to start covers this one too.
#[tokio::test]
async fn a_resume_now_abandoned_partway_says_couldnt_resume() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("fix the build", "m-1").await;
    f.gate.arm();
    let service = f.core.limit_resume.clone();
    let click = tokio::spawn(async move { service.act(CHAT, LimitResumeAction::ResumeNow).await });
    f.gate.is_reached().await;
    click.abort();
    assert!(click.await.unwrap_err().is_cancelled());
    f.gate.release();

    let later = Utc::now() + chrono::Duration::minutes(3);
    f.core.limit_resume.review(later, false).await;
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    assert_eq!(f.runs(), 1);
    f.done().await;
}

/// The run came and went before it did anything. The Stop still stands, so the
/// queue it paused stays paused.
#[tokio::test]
async fn a_stop_on_a_resend_that_never_started_keeps_the_queue_paused() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            limited(Some(reset))
        } else {
            completed()
        }
    });
    f.stopped("first", "m-1").await;
    f.gate.refuse.store(true, Ordering::SeqCst);
    f.at(after(reset)).await;
    assert_eq!(f.runs(), 1);
    f.gate.refuse.store(false, Ordering::SeqCst);

    f.core
        .doc_host
        .queue_message(CHAT, "queued", Vec::new())
        .unwrap();
    f.core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    wait_for(|| !f.core.limit_resume.keeps(CHAT), "the Stop").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.queued(), 1, "the Stop paused it");
    assert_eq!(f.runs(), 1);
    f.done().await;
}

/// A failure coming back from the send that lost the claim says nothing about
/// the one that holds it.
#[tokio::test]
async fn a_late_send_failing_leaves_the_live_claim_alone() {
    let reset = in_an_hour();
    let f = fixture(move |run| {
        if run == 0 {
            sessionless(limited_midway(Some(reset)))
        } else {
            completed()
        }
    });
    let images = tempfile::tempdir().unwrap();
    let image = images.path().join("shot.png");
    std::fs::write(&image, b"png").unwrap();
    let request = with_image("look at this", &image);
    f.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request, Some("m-1".into()))
        .await
        .unwrap();
    wait_for(|| f.wait().is_some(), "the limit").await;
    f.settle().await;

    f.gate.arm();
    let late = f.review_in_background(after(reset));
    f.gate.is_reached().await;
    let later = after(reset) + chrono::Duration::minutes(3);
    f.core.limit_resume.review(later, false).await;
    let service = f.core.limit_resume.clone();
    let click = tokio::spawn(async move { service.act(CHAT, LimitResumeAction::ResumeNow).await });
    wait_for(|| f.gate.reached() == 2, "the second send").await;

    // Past both sends' first look at the file, and the late one fails on it.
    std::fs::remove_file(&image).unwrap();
    f.gate.release_one();
    late.await.unwrap();
    assert_eq!(f.wait(), None, "the click's send is still under way");

    f.gate.release();
    assert!(click.await.unwrap().is_err());
    assert_eq!(f.wait().unwrap().state, LimitWaitState::Failed);
    assert_eq!(f.runs(), 1);
    f.done().await;
}
