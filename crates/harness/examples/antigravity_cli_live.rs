//! live check of the Antigravity CLI runtime: which program a launch picks,
//! whether the CLI says it is signed in, a one-turn run, and (with
//! `--sign-in`) that the sign-in page's url reaches Halterio instead of a
//! browser. `--install` first installs the pinned CLI the way Settings does.
//!
//! keep it away from real logins:
//! `HOME=$(mktemp -d) HALTERIO_ADAPTERS_DIR=$(mktemp -d) cargo run -p halterio-harness --example antigravity_cli_live -- --install --sign-in`
//! or point `ANTIGRAVITY_CLI` at a CLI you downloaded.
use std::time::Duration;

use futures::StreamExt;
use halterio_harness::Harness;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    if flag("--install") {
        let started = std::time::Instant::now();
        halterio_harness::acp::install_harness(halterio_proto::HarnessId::Antigravity)
            .await
            .expect("install the pinned CLI");
        println!("installed in {:.1}s", started.elapsed().as_secs_f32());
    }
    let harness = halterio_harness::AcpHarness::antigravity();
    let (program, runtime) = harness.antigravity_runtime().expect("a runtime resolves");
    println!("runtime: {runtime:?} at {}", program.display());
    println!(
        "signed in: {:?}",
        halterio_harness::acp::antigravity_signed_in(&program).await
    );

    let workspace = std::env::temp_dir().join("antigravity-cli-live");
    std::fs::create_dir_all(&workspace).unwrap();
    let request = halterio_proto::RunRequest {
        account: None,
        mcp: None,
        prompt: "Reply with the single word: pong".into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: workspace.to_string_lossy().into_owned(),
        sandbox: halterio_proto::SandboxLevel::ReadOnly,
        auto_approve: false,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env: Default::default(),
    };
    let (_steer, steering) = tokio::sync::mpsc::channel(1);
    let controls = halterio_harness::RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(|_| tokio::sync::oneshot::channel().1),
        steering,
        interrupt: Default::default(),
        turn: Default::default(),
    };
    match harness.run(request, controls).await {
        Ok(mut events) => {
            let outcome = tokio::time::timeout(Duration::from_secs(180), async {
                while let Some(event) = events.next().await {
                    println!("event: {event:?}");
                }
            })
            .await;
            if outcome.is_err() {
                println!("run still going after 180s");
            }
        }
        Err(error) => println!("run refused: {error}"),
    }

    if flag("--sign-in") {
        let (url_tx, mut url_rx) = tokio::sync::mpsc::unbounded_channel();
        let sign_in = harness.sign_in(Some("/usr/bin/true".into()), move |progress| {
            let _ = url_tx.send(progress);
        });
        tokio::select! {
            result = sign_in => println!("sign-in ended first: {result:?}"),
            progress = tokio::time::timeout(Duration::from_secs(60), url_rx.recv()) => {
                match progress {
                    Ok(Some(halterio_harness::acp::SignInProgress::OpenBrowser(url))) => {
                        let shown = url.split('?').next().unwrap_or_default();
                        println!("sign-in page captured: {shown}?…");
                    }
                    other => println!("no sign-in url: {other:?}"),
                }
            }
        }
    }
}
