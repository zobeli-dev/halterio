//! A side chat whose first Run the host rejects (Phase 7 follow-up to O1,
//! O2 and O3): the parent's waits settle at once with the host's reason, and
//! a parent that didn't wait hears about it in a report. End to end through
//! the engine and the parent's own MCP server; the child's worktree asks for
//! a base that doesn't exist, so `git worktree add` fails at drain time.

use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use serde_json::{Value, json};

/// Codex, not the mock: agents aren't offered the mock harness.
const HARNESS: HarnessId = HarnessId::Codex;
const PROJECT: &str = "space-waits";
const REPORT: &str = "[Report from a Halterio side chat you started";

/// Answers every prompt at once and records it.
struct Answer(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl Harness for Answer {
    fn id(&self) -> HarnessId {
        HARNESS
    }
    fn display_name(&self) -> &str {
        "Instant"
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
        self.0.lock().unwrap().push(request.prompt.clone());
        Ok(futures::stream::iter([
            Ok(AgentEvent::TextDelta {
                text: "done".into(),
            }),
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

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    parent: Tools,
    _dir: tempfile::TempDir,
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

async fn rig() -> Rig {
    // Never the person's ~/.halterio/worktrees, should a worktree be made.
    static WORKTREES: Once = Once::new();
    WORKTREES.call_once(|| {
        let dir = std::env::temp_dir().join(format!("halterio-waits-{}", std::process::id()));
        // SAFETY: set once, before any engine in this binary reads it.
        unsafe { std::env::set_var("HALTERIO_WORKTREES_DIR", dir) };
    });
    let dir = tempfile::tempdir().unwrap();
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Answer(prompts.clone())));
    let core =
        EngineCore::assemble(&dir.path().join("data"), Arc::new(registry), HARNESS, None).unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(work.join("README"), "hi\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "init"]);
    core.workspace
        .create_space(PROJECT, &core.device_id, work.to_str().unwrap(), None, true)
        .unwrap();
    core.workspace
        .create_chat("parent", Some(PROJECT), None, None, None)
        .unwrap();
    core.workspace.rename_chat("parent", "Lead").unwrap();
    core.workspace
        .set_chat_config(
            "parent",
            &ChatConfig {
                account: None,
                harness: HARNESS,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
            },
        )
        .unwrap();
    let parent = Tools::new(Arc::new(Halterio::with_client(
        halterio_rpc::memory_client(core.rpc_service()),
        Origin {
            chat_id: Some("parent".into()),
            device_id: Some(core.device_id.clone()),
        },
    )));
    Rig {
        core,
        prompts,
        parent,
        _dir: dir,
    }
}

impl Rig {
    async fn create(&self, title: &str, worktree: Value, wait: bool) -> Value {
        self.parent
            .call(
                "create_chat",
                json!({
                    "project": PROJECT, "harness": "codex", "title": title,
                    "prompt": format!("{title}: do it"), "worktree": worktree,
                    "wait": wait, "timeout_secs": 60,
                }),
            )
            .await
            .unwrap()
    }

    fn reports(&self) -> Vec<String> {
        self.prompts
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.starts_with(REPORT) || p.starts_with("[Reports from"))
            .cloned()
            .collect()
    }
}

fn assert_rejected(turn: &Value) {
    assert_eq!(turn["outcome"], "rejected", "{turn}");
    assert_eq!(turn["timedOut"], false, "{turn}");
    let reason = turn["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("no-such-ref"), "{turn}");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_wait_settles_when_the_first_run_is_rejected() {
    let rig = rig().await;
    let started = Instant::now();

    // create_chat { wait: true }.
    let bad = rig
        .create("Bad", json!({ "base": "no-such-ref" }), true)
        .await;
    assert_rejected(&bad["turn"]);
    let bad = bad["chatId"].as_str().unwrap().to_owned();

    // wait_for_turn, which settles again at once.
    let waited = rig
        .parent
        .call("wait_for_turn", json!({ "chat": bad, "timeout_secs": 60 }))
        .await
        .unwrap();
    assert_rejected(&waited["turn"]);

    // until any returns the rejected chat, while a good one may still run.
    let good = rig.create("Good", json!(false), false).await;
    let good = good["chatId"].as_str().unwrap().to_owned();
    let other_bad = rig
        .create("Bad too", json!({ "base": "no-such-ref" }), false)
        .await;
    let other_bad = other_bad["chatId"].as_str().unwrap().to_owned();
    let waited = rig
        .parent
        .call(
            "wait_for_chats",
            json!({ "chats": [other_bad], "until": "any", "timeout_secs": 60 }),
        )
        .await
        .unwrap();
    assert_eq!(waited["timedOut"], false, "{waited}");
    assert_eq!(
        waited["settled"][0]["chatId"],
        other_bad.as_str(),
        "{waited}"
    );
    assert_rejected(&waited["settled"][0]["turn"]);

    // until all counts it next to the one that completed.
    let waited = rig
        .parent
        .call(
            "wait_for_chats",
            json!({ "chats": [good, bad], "until": "all", "timeout_secs": 60 }),
        )
        .await
        .unwrap();
    assert_eq!(waited["timedOut"], false, "{waited}");
    assert_eq!(waited["pending"], json!([]), "{waited}");
    for entry in waited["settled"].as_array().unwrap() {
        if entry["chatId"] == good.as_str() {
            assert_eq!(entry["turn"]["outcome"], "completed", "{waited}");
        } else {
            assert_rejected(&entry["turn"]);
        }
    }
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    // The bad children never ran, and no worktree was left behind.
    let prompts = rig.prompts.lock().unwrap().clone();
    assert!(prompts.iter().all(|p| !p.contains("Bad")), "{prompts:#?}");
    // Every rejection was seen by a wait, so none is reported.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports(), Vec::<String>::new());
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_did_not_wait_hears_the_child_never_started() {
    let rig = rig().await;
    let bad = rig
        .create("Bad", json!({ "base": "no-such-ref" }), false)
        .await;
    let bad = bad["chatId"].as_str().unwrap().to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let report = loop {
        if let Some(report) = rig.reports().into_iter().next() {
            break report;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no report; prompts: {:#?}",
            rig.prompts.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        report.contains(&format!("chat {bad}, never started")),
        "{report}"
    );
    assert!(report.contains("no-such-ref"), "{report}");
    // Once.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(rig.reports().len(), 1, "{:#?}", rig.prompts.lock().unwrap());
    rig.core.shutdown().await;
}
