//! IM2 by hand: a real engine core, a mock turn, and the system's own list of
//! sleep holds (`pmset -g assertions` on macOS, `systemd-inhibit --list` on
//! Linux). Prints what it sees at each step and exits non-zero on a surprise.
//!
//! 1. While agents work: nothing held before the turn, held during it and
//!    for the release delay after, gone after that.
//! 2. Always: held with nothing running; engine shutdown drops it.
//! 3. A child engine on Always, killed: the system drops its hold.
//!
//! `HALTERIO_MOCK_DELAY_MS=1500 cargo run -p halterio-engine --example keep_awake_live`
//! (needs a desktop system; Windows has no list to read, so it isn't covered).

use std::sync::Arc;
use std::time::{Duration, Instant};

use halterio_engine::EngineCore;
use halterio_engine::keep_awake::RELEASE_DELAY;
use halterio_proto::{HarnessId, RunRequest, SandboxLevel, SessionStatus};
use halterio_rpc::methods;

const CHAT: &str = "keep-awake-live";
const NAME: &str = "Halterio is keeping this computer awake";

/// The system's hold rows naming Halterio and process `pid`.
fn holds(pid: u32) -> Vec<String> {
    let output = if cfg!(target_os = "macos") {
        std::process::Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
    } else {
        std::process::Command::new("systemd-inhibit")
            .args(["--list", "--no-pager"])
            .output()
    };
    let text = output
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    text.lines()
        .filter(|line| {
            let pid = pid.to_string();
            line.contains(NAME)
                && (line.contains(&format!("pid {pid}("))
                    || line.split_whitespace().any(|w| w == pid))
        })
        .map(|line| line.trim().to_string())
        .collect()
}

fn check(step: &str, pid: u32, want: bool, failures: &mut Vec<String>) {
    let rows = holds(pid);
    let held = !rows.is_empty();
    println!(
        "[{step}] held={held} {}",
        rows.first().map(String::as_str).unwrap_or("")
    );
    if held != want {
        failures.push(format!("{step}: wanted held={want}, saw held={held}"));
    }
}

async fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn assemble(dir: &std::path::Path) -> EngineCore {
    EngineCore::assemble(
        dir,
        Arc::new(halterio_engine::registry::default_registry()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles")
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("halterio_engine::keep_awake=info")
        .with_writer(std::io::stderr)
        .init();
    let pid = std::process::id();

    // 3's child: hold on Always until killed.
    if std::env::args().any(|a| a == "--always-child") {
        let tmp = tempfile::tempdir().unwrap();
        let core = assemble(tmp.path());
        let client = halterio_rpc::memory_client(core.rpc_service());
        client
            .call(
                methods::SET_KEEP_AWAKE,
                serde_json::json!({ "mode": "always" }),
            )
            .await
            .unwrap();
        println!("child ready");
        tokio::time::sleep(Duration::from_secs(600)).await;
        return;
    }

    let mut failures = Vec::new();
    let tmp = tempfile::tempdir().unwrap();
    let core = assemble(tmp.path());
    let client = halterio_rpc::memory_client(core.rpc_service());
    let status = client
        .call(methods::GET_KEEP_AWAKE, serde_json::json!({}))
        .await
        .unwrap();
    println!("GetKeepAwake: {status}");
    check("off, idle", pid, false, &mut failures);

    // 1. While agents work.
    client
        .call(
            methods::SET_KEEP_AWAKE,
            serde_json::json!({ "mode": "whileWorking" }),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    check("while agents work, idle", pid, false, &mut failures);

    client
        .call(
            methods::MUTATE,
            serde_json::json!({ "op": "createChat", "chatId": CHAT, "deviceId": core.device_id }),
        )
        .await
        .unwrap();
    core.workspace.rename_chat(CHAT, "Keep awake").unwrap();
    let sessions = core.sessions.watch_sessions();
    let working = |sessions: &tokio::sync::watch::Receiver<Vec<halterio_proto::Session>>| {
        sessions
            .borrow()
            .iter()
            .any(|s| s.chat_id == CHAT && s.status == SessionStatus::Working)
    };
    core.doc_host
        .queue_command(
            CHAT,
            halterio_doc::SessionCommandPayload::Run {
                request: RunRequest {
                    account: None,
                    mcp: None,
                    prompt: "hello".into(),
                    harness: None,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: tmp.path().display().to_string(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: true,
                    attachments: Vec::new(),
                    worktree: None,
                    resume: None,
                    env: Default::default(),
                },
                message_id: "keep-awake-live-1".into(),
            },
        )
        .unwrap();
    wait_until("the turn to start", Duration::from_secs(20), || {
        working(&sessions)
    })
    .await;
    let started = Instant::now();
    tokio::time::sleep(Duration::from_secs(1)).await;
    check("turn running", pid, true, &mut failures);
    wait_until("the turn to settle", Duration::from_secs(300), || {
        !working(&sessions)
    })
    .await;
    let settled = Instant::now();
    println!(
        "turn ran {:.1}s; release delay {}s",
        (settled - started).as_secs_f32(),
        RELEASE_DELAY.as_secs()
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    check("5 s after the turn", pid, true, &mut failures);
    tokio::time::sleep(RELEASE_DELAY - Duration::from_secs(8)).await;
    check("3 s before the delay ends", pid, true, &mut failures);
    tokio::time::sleep(Duration::from_secs(6)).await;
    check("3 s after the delay ended", pid, false, &mut failures);

    // 2. Always, then shutdown.
    client
        .call(
            methods::SET_KEEP_AWAKE,
            serde_json::json!({ "mode": "always" }),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    check("always, idle", pid, true, &mut failures);
    core.shutdown().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    check("after engine shutdown", pid, false, &mut failures);

    // 3. A killed engine.
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg("--always-child")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let child_pid = child.id().unwrap();
    {
        use tokio::io::AsyncBufReadExt;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        while let Some(line) = lines.next_line().await.unwrap() {
            if line == "child ready" {
                break;
            }
        }
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    check("child engine on always", child_pid, true, &mut failures);
    child.kill().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    check("child engine killed", child_pid, false, &mut failures);

    if failures.is_empty() {
        println!("all checks passed");
    } else {
        for failure in &failures {
            eprintln!("FAILED {failure}");
        }
        std::process::exit(1);
    }
}
