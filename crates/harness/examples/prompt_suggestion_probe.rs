//! Opt-in live check of suggested next prompts
//! (docs/design/prompt-suggestions.md): two short turns, then what the
//! provider predicts. Uses real model quota in a disposable folder.
//! `cargo run -p halterio-harness --example prompt_suggestion_probe -- <claude|codex> [model]`
use std::{sync::Arc, time::Duration};

use futures::StreamExt;
use halterio_harness::{
    CancellationToken, ClaudeHarness, CodexHarness, Harness, RunControls, SteerMessage,
};
use halterio_proto::prompt_suggestion::PROMPT_SUGGESTIONS_ENV;
use halterio_proto::{AgentEvent, DoneStatus, RunRequest, SandboxLevel};
use tokio::sync::{mpsc, oneshot};

const PROMPTS: [&str; 2] = [
    "I'm planning a hello.py that prints hello. Propose a plan in one sentence and ask \
     whether to write it. Use no tools.",
    "Add a --name flag. Say the plan again in one sentence and ask whether to go ahead. \
     Use no tools.",
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let name = std::env::args().nth(1).expect("claude or codex");
    let harness: Arc<dyn Harness> = match name.as_str() {
        "claude" => Arc::new(ClaudeHarness::new()),
        "codex" => Arc::new(CodexHarness::new()),
        _ => anyhow::bail!("only Claude Code and Codex predict prompts"),
    };
    let workspace = tempfile::tempdir()?;
    let (steer, steering) = mpsc::channel(4);
    let interrupt = CancellationToken::new();
    let request = RunRequest {
        account: None,
        mcp: None,
        prompt: PROMPTS[0].into(),
        harness: None,
        model: std::env::args().nth(2),
        reasoning: None,
        model_options: Default::default(),
        cwd: workspace.path().to_string_lossy().into_owned(),
        sandbox: SandboxLevel::DangerFullAccess,
        auto_approve: true,
        attachments: vec![],
        worktree: None,
        resume: None,
        env: [(PROMPT_SUGGESTIONS_ENV.to_owned(), "1".to_owned())].into(),
    };
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        steering,
        interrupt: interrupt.clone(),
        request_input: Box::new(|_| {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(vec![]);
            rx
        }),
        turn: Default::default(),
    };
    let mut stream = harness.run(request, controls).await?;
    let mut turns = 0;
    let suggestion = tokio::time::timeout(Duration::from_secs(120), async {
        while let Some(event) = stream.next().await {
            match event? {
                AgentEvent::Done { status, error, .. } => {
                    anyhow::ensure!(status == DoneStatus::Completed, "{status:?} {error:?}");
                    turns += 1;
                    if turns == 1 {
                        steer
                            .send(SteerMessage {
                                prompt: PROMPTS[1].into(),
                                message_id: None,
                                attachments: Vec::new(),
                                config: None,
                            })
                            .await?;
                    }
                }
                AgentEvent::PromptSuggestion { text } if turns == 2 => return Ok(text),
                _ => {}
            }
        }
        anyhow::bail!("the stream ended without a suggestion")
    })
    .await;
    interrupt.cancel();
    while stream.next().await.is_some() {}
    println!("PASS {name}: {:?}", suggestion??);
    Ok(())
}
