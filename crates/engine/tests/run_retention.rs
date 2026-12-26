//! The engine must not keep memory per agent run (performance budget, soak).
//!
//! Mirrors the soak in `scripts/perf-bench.mjs`: a new chat streams the
//! bundled replay (`scripts/fixtures/resource-stream.jsonl`, 52 KB of
//! reasoning and text) and is deleted once the turn settles, again and again.
//! The harness parks between turns like Claude Code's persistent CLI. Live
//! heap bytes, counted by this test binary's allocator, may grow only by a
//! bounded amount per run once the engine is warm. Before deleting a chat
//! ended its parked runtime, each run kept its doc for the 30-minute idle
//! window: about 2 MiB per run.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;

use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};
use halterio_rpc::methods;

/// Live heap bytes of the whole test process.
struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            LIVE.fetch_add(
                new_size as isize - layout.size() as isize,
                Ordering::Relaxed,
            );
        }
        new
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const REPLAY_PROMPT: &str = "Replay";

/// The replay's reasoning and text deltas, in order.
fn replay_events() -> Vec<AgentEvent> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/fixtures/resource-stream.jsonl"
    );
    std::fs::read_to_string(path)
        .expect("the bundled replay fixture")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
            serde_json::from_value::<AgentEvent>(value["event"].take()).unwrap()
        })
        .filter(|event| {
            matches!(
                event,
                AgentEvent::TextDelta { .. } | AgentEvent::ReasoningDelta { .. }
            )
        })
        .collect()
}

/// Streams the replay, completes the turn and keeps its stream open until
/// the engine ends the runtime, as Claude Code's persistent CLI does between
/// turns. Any other prompt (a title request) completes at once.
struct ReplayHarness {
    events: Vec<AgentEvent>,
}

#[async_trait]
impl Harness for ReplayHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Replay"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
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
        let done = AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("replay-session".into()),
        };
        if request.prompt != REPLAY_PROMPT {
            return Ok(futures::stream::iter(vec![Ok(done)]).boxed());
        }
        let mut script = vec![AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "replay-session".into(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        }];
        script.extend(self.events.iter().cloned());
        script.push(done);
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(64);
        let interrupt = controls.interrupt.clone();
        tokio::spawn(async move {
            for event in script {
                // Paced, so the doc commits and snapshots during the stream
                // as it does live (the replay's own cadence is 40 ms).
                tokio::time::sleep(Duration::from_millis(2)).await;
                if tx.send(Ok(event)).await.is_err() {
                    return;
                }
            }
            // Parked: the runtime lives until the engine ends it.
            interrupt.cancelled().await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleted_chats_runs_leave_no_memory_behind() {
    const WARMUP_RUNS: usize = 3;
    const MEASURED_RUNS: usize = 10;
    // Measured on Linux: 330 KB per run while deleted chats kept their
    // parked runtimes, 16 KB once deleting ended them (the workspace doc's
    // tombstoned row and other per-chat bookkeeping).
    const BUDGET_PER_RUN: isize = 64 * 1024;

    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(ReplayHarness {
        events: replay_events(),
    }));
    let core = EngineCore::assemble(
        &dir.path().join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let client = halterio_rpc::memory_client(core.rpc_service());
    let device = client.call(methods::LOCAL_DEVICE, json!({})).await.unwrap();
    let space = uuid::Uuid::new_v4().to_string();
    client
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": space, "deviceId": device["deviceId"],
                "path": cwd.to_string_lossy()}),
        )
        .await
        .unwrap();

    let mut live_after = Vec::new();
    for run in 0..WARMUP_RUNS + MEASURED_RUNS {
        let chat = uuid::Uuid::new_v4().to_string();
        client
            .call(
                methods::MUTATE,
                json!({"op": "createChat", "chatId": chat, "spaceId": space,
                    "config": {"harness": "mock", "model": "mock-1", "reasoning": null,
                        "sandbox": "workspace-write"}}),
            )
            .await
            .unwrap();
        let command = serde_json::to_value(SessionCommandPayload::Run {
            request: RunRequest {
                account: None,
                mcp: None,
                prompt: REPLAY_PROMPT.into(),
                harness: None,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                cwd: cwd.to_string_lossy().into_owned(),
                sandbox: SandboxLevel::WorkspaceWrite,
                auto_approve: true,
                attachments: Vec::new(),
                worktree: None,
                resume: None,
                env: Default::default(),
            },
            message_id: uuid::Uuid::new_v4().to_string(),
        })
        .unwrap();
        client
            .call(
                methods::QUEUE_COMMAND,
                json!({"chatId": chat, "command": command}),
            )
            .await
            .unwrap();
        // The turn completes and the runtime parks.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let parked = core.sessions.session_status(&chat).is_some_and(|session| {
                session.status == SessionStatus::Idle && session.last_turn_outcome.is_some()
            });
            if parked {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "run {run} did not complete"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        client
            .call(methods::MUTATE, json!({"op": "deleteChat", "chatId": chat}))
            .await
            .unwrap();
        // Teardown and the last snapshot flush (1 s debounce) settle.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        live_after.push(LIVE.load(Ordering::Relaxed));
    }

    let warm = live_after[WARMUP_RUNS - 1];
    let last = *live_after.last().unwrap();
    let per_run = (last - warm) / MEASURED_RUNS as isize;
    let kib: Vec<isize> = live_after.iter().map(|bytes| bytes / 1024).collect();
    eprintln!("live heap after each run (KiB): {kib:?}; {per_run} bytes per run once warm");
    assert!(
        per_run <= BUDGET_PER_RUN,
        "the engine kept {per_run} bytes per run (budget {BUDGET_PER_RUN}); live KiB per run: {kib:?}"
    );
}
