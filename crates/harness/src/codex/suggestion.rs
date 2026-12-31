//! The suggested next prompt (docs/design/prompt-suggestions.md):
//! `thread/sample` asks the model one question over a finished turn without
//! adding anything to the thread, and reuses the turn's prompt cache (live,
//! 0.177.4: 14k of 16k input tokens cached, about 5 s). It runs no tools. A
//! Codex without the method refuses it, and so does one whose thread has
//! moved on; either way there is just no suggestion.

use std::time::Duration;

use futures::future::BoxFuture;
use serde_json::{Value, json};

use crate::jsonrpc::RpcClient;

/// A prediction later than this has nobody waiting for it.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The prediction under way: its text, or `None` when there is none.
pub(super) type Pending = BoxFuture<'static, Option<String>>;

/// Ask for the next prompt after `turn_id`, `thread_id`'s latest turn.
pub(super) fn sample(client: &RpcClient, thread_id: &str, turn_id: &str) -> Pending {
    let answer = client.request_now(
        "thread/sample",
        json!({
            "threadId": thread_id,
            "expectedTurnId": turn_id,
            "turnTrigger": "automation",
            "prompt": halterio_proto::prompt_suggestion::INSTRUCTION,
            "effort": "low",
        }),
    );
    Box::pin(async move {
        match tokio::time::timeout(TIMEOUT, answer).await {
            Ok(Ok(response)) => response
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_owned),
            Ok(Err(error)) => {
                tracing::debug!(
                    target: "halterio_harness::codex",
                    %error,
                    "no suggested next prompt"
                );
                None
            }
            Err(_) => None,
        }
    })
}
