//! Stopping ONE of the agent's own subagents (`StopSubagent`): the mock
//! harness's `/hold-subagents` run keeps two subagents working until each is
//! stopped. A stop ends that subagent's transcript (aborted), leaves the
//! other one streaming and the parent turn working; stopping the second lets
//! the parent turn finish. The CLIs' own wire calls are proven in the
//! harness tests (`stop_task`, `turn/interrupt` on the child thread) and
//! against the real CLIs in `subagent_controls_live.rs`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use halterio_doc::{MessageRole, MessageStatus, SessionMessageEntry};
use halterio_engine::sessions::SubagentStop;
use halterio_engine::{EngineCore, EngineProfile, HarnessRegistry};
use halterio_harness::mock::MockHarness;
use halterio_harness::mock_subagents::{PROMPT, SPAWNS};
use halterio_proto::{HarnessId, RunRequest, SandboxLevel, SessionStatus};

const CHAT: &str = "chat-sub-stop";

fn assemble(dir: &Path) -> EngineCore {
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(MockHarness { script: Vec::new() }));
    let profile = EngineProfile::development(dir, "test-org", "test-user");
    EngineCore::assemble_with_profile(profile, registry, HarnessId::Mock, None).unwrap()
}

fn request(prompt: &str, dir: &Path) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: dir.display().to_string(),
        sandbox: SandboxLevel::ReadOnly,
        auto_approve: true,
        attachments: vec![],
        worktree: None,
        resume: None,
        env: Default::default(),
    }
}

fn entries(core: &EngineCore, doc: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(doc)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap_or_default()
}

/// The status of the subagent transcript's last assistant entry.
fn last_status(core: &EngineCore, doc: &str) -> Option<MessageStatus> {
    entries(core, doc)
        .iter()
        .rev()
        .find(|e| e.role == MessageRole::Assistant)
        .and_then(|e| e.status)
}

fn status(core: &EngineCore) -> Option<SessionStatus> {
    core.sessions.session_status(CHAT).map(|s| s.status)
}

async fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn sub_doc(spawn: &str) -> String {
    format!("{CHAT}--sub--{spawn}")
}

#[tokio::test]
async fn stopping_one_subagent_ends_it_alone_and_the_parent_turn_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path());
    let (one, two) = (sub_doc(SPAWNS[0]), sub_doc(SPAWNS[1]));
    // Nothing runs yet: nothing to stop.
    assert_eq!(
        core.sessions.stop_subagent(CHAT, &one).unwrap(),
        SubagentStop::NotRunning
    );
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            request(PROMPT, dir.path()),
            Some("user-prompt".into()),
        )
        .await
        .unwrap();
    wait_for("both subagents streaming", || {
        last_status(&core, &one) == Some(MessageStatus::Streaming)
            && last_status(&core, &two) == Some(MessageStatus::Streaming)
    })
    .await;

    assert_eq!(
        core.sessions.stop_subagent(CHAT, &one).unwrap(),
        SubagentStop::Sent
    );
    wait_for("the stopped subagent's transcript ends aborted", || {
        last_status(&core, &one) == Some(MessageStatus::Aborted)
    })
    .await;
    // The other subagent and the parent turn are untouched.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(last_status(&core, &two), Some(MessageStatus::Streaming));
    assert_eq!(status(&core), Some(SessionStatus::Working));
    assert_eq!(
        core.sessions
            .session_status(CHAT)
            .map(|s| s.running_subagents),
        Some(1)
    );
    // A subagent doc id of this session whose spawn the CLI never made is
    // still passed on (`Sent` means passed on, not landed); the driver drops
    // it and nothing else is touched.
    assert_eq!(
        core.sessions
            .stop_subagent(CHAT, &format!("{CHAT}--sub--nobody"))
            .unwrap(),
        SubagentStop::Sent,
        "a clean spawn id is passed on; the driver ignores a spawn it doesn't know"
    );
    assert_eq!(status(&core), Some(SessionStatus::Working));

    assert_eq!(
        core.sessions.stop_subagent(CHAT, &two).unwrap(),
        SubagentStop::Sent
    );
    wait_for("the parent turn finishes", || {
        status(&core) == Some(SessionStatus::Idle)
    })
    .await;
    assert_eq!(last_status(&core, &two), Some(MessageStatus::Aborted));
    let parent = entries(&core, CHAT);
    let last = parent.last().expect("parent reply");
    assert_eq!(last.status, Some(MessageStatus::Complete));
    assert!(
        last.parts.iter().any(|part| matches!(
            part,
            halterio_doc::MessagePart::Text { text, .. } if text.contains("Both scouts are stopped.")
        )),
        "{last:?}"
    );
}
