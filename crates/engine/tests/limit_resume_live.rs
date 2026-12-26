//! A real CLI hitting a plan limit, without a real plan: the CLI talks to a
//! fake API on loopback that refuses it the way the provider does, then lets
//! it through once the test "resets" it. Everything that matters between the
//! CLI's stdout and the transcript is real, and no quota is spent.
//!
//! HALTERIO_TEST_HARNESS=claude|codex \
//!   cargo test -p halterio-engine --test limit_resume_live -- --ignored --nocapture

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_doc::{MessagePart, MessageRole, SessionCommandPayload};
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{ClaudeHarness, CodexHarness, Harness};
use halterio_proto::limit_resume::LimitWaitState;
use halterio_proto::{ChatConfig, RunRequest, SandboxLevel, SessionStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CHAT: &str = "chat-limit-live";
const REPLY: &str = "Back after the limit.";

#[derive(Default)]
struct Api {
    open: AtomicBool,
    posts: Mutex<Vec<String>>,
    reset: Mutex<i64>,
}

impl Api {
    fn turns(&self) -> usize {
        self.posts.lock().unwrap().len()
    }
}

fn response(status: &str, headers: &[(&str, String)], body: &str) -> String {
    let mut out = format!("HTTP/1.1 {status}\r\n");
    for (key, value) in headers {
        out.push_str(&format!("{key}: {value}\r\n"));
    }
    out.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    ));
    out
}

fn sse(events: &[(&str, serde_json::Value)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect()
}

fn claude_refusal(reset: i64) -> String {
    let body = serde_json::json!({"type":"error","error":{"type":"rate_limit_error",
        "message":"This request would exceed your account's rate limit."}});
    response(
        "429 Too Many Requests",
        &[
            ("content-type", "application/json".into()),
            ("anthropic-ratelimit-unified-status", "rejected".into()),
            ("anthropic-ratelimit-unified-reset", reset.to_string()),
            (
                "anthropic-ratelimit-unified-representative-claim",
                "five_hour".into(),
            ),
            ("anthropic-ratelimit-unified-5h-status", "rejected".into()),
            ("anthropic-ratelimit-unified-5h-reset", reset.to_string()),
            ("anthropic-ratelimit-unified-5h-utilization", "1.0".into()),
            (
                "anthropic-ratelimit-unified-overage-status",
                "rejected".into(),
            ),
            (
                "anthropic-ratelimit-unified-overage-disabled-reason",
                "org_level_disabled".into(),
            ),
        ],
        &body.to_string(),
    )
}

fn claude_reply() -> String {
    use serde_json::json;
    let body = sse(&[
        (
            "message_start",
            json!({"type":"message_start","message":{"id":"msg_1","type":"message",
            "role":"assistant","model":"claude-haiku-4-5","content":[],"stop_reason":null,
            "stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}),
        ),
        (
            "content_block_start",
            json!({"type":"content_block_start","index":0,
            "content_block":{"type":"text","text":""}}),
        ),
        (
            "content_block_delta",
            json!({"type":"content_block_delta","index":0,
            "delta":{"type":"text_delta","text":REPLY}}),
        ),
        (
            "content_block_stop",
            json!({"type":"content_block_stop","index":0}),
        ),
        (
            "message_delta",
            json!({"type":"message_delta",
            "delta":{"stop_reason":"end_turn","stop_sequence":null},
            "usage":{"output_tokens":5}}),
        ),
        ("message_stop", json!({"type":"message_stop"})),
    ]);
    response(
        "200 OK",
        &[("content-type", "text/event-stream".into())],
        &body,
    )
}

fn codex_refusal(reset: i64) -> String {
    let body = serde_json::json!({"error":{"type":"usage_limit_reached",
        "message":"The usage limit has been reached","plan_type":"plus","resets_at":reset}});
    response(
        "429 Too Many Requests",
        &[
            ("content-type", "application/json".into()),
            ("x-codex-primary-used-percent", "100".into()),
            ("x-codex-primary-window-minutes", "300".into()),
            ("x-codex-primary-reset-at", reset.to_string()),
        ],
        &body.to_string(),
    )
}

fn codex_reply() -> String {
    use serde_json::json;
    let item = json!({"type":"message","id":"msg_1","role":"assistant","status":"completed",
        "content":[{"type":"output_text","text":REPLY,"annotations":[]}]});
    let body = sse(&[
        (
            "response.created",
            json!({"type":"response.created",
            "response":{"id":"resp_1"}}),
        ),
        (
            "response.output_item.done",
            json!({"type":"response.output_item.done","item":item}),
        ),
        (
            "response.completed",
            json!({"type":"response.completed","response":{"id":"resp_1",
            "output":[],"usage":{"input_tokens":1,"input_tokens_details":null,"output_tokens":1,
            "output_tokens_details":null,"total_tokens":2}}}),
        ),
    ]);
    response(
        "200 OK",
        &[("content-type", "text/event-stream".into())],
        &body,
    )
}

/// Answers one request per connection: the turn endpoints are refused until
/// the test opens them, and anything else is a 404.
async fn serve(listener: tokio::net::TcpListener, api: Arc<Api>, codex: bool) {
    while let Ok((mut socket, _)) = listener.accept().await {
        let api = api.clone();
        tokio::spawn(async move {
            let mut request = Vec::new();
            let mut chunk = [0u8; 16 * 1024];
            let (head, length) = loop {
                let Ok(read) = socket.read(&mut chunk).await else {
                    return;
                };
                if read == 0 {
                    return;
                }
                request.extend_from_slice(&chunk[..read]);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&request[..end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                break (head, end + 4 + length);
            };
            while request.len() < length {
                let Ok(read) = socket.read(&mut chunk).await else {
                    return;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            let path = head
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            let post = head.starts_with("POST");
            let turn = post
                && (path.starts_with("/v1/messages?")
                    || path == "/v1/messages"
                    || path == "/v1/responses");
            let reply = if !turn {
                println!(
                    "fake api: {} -> 404",
                    head.lines().next().unwrap_or_default()
                );
                response("404 Not Found", &[], "")
            } else {
                let body = String::from_utf8_lossy(&request).to_string();
                api.posts.lock().unwrap().push(body);
                let open = api.open.load(Ordering::Acquire);
                println!(
                    "fake api: turn request, {}",
                    if open { "served" } else { "refused" }
                );
                let reset = *api.reset.lock().unwrap();
                match (codex, open) {
                    (false, false) => claude_refusal(reset),
                    (false, true) => claude_reply(),
                    (true, false) => codex_refusal(reset),
                    (true, true) => codex_reply(),
                }
            };
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
    }
}

async fn wait_for<F: FnMut() -> bool>(mut predicate: F, what: &str, seconds: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn transcript(core: &EngineCore) -> Vec<(MessageRole, String)> {
    let entries = core
        .doc_host
        .open(CHAT)
        .ok()
        .and_then(|handle| handle.doc().read_entries().ok())
        .unwrap_or_default();
    entries
        .into_iter()
        .map(|entry| {
            let text: Vec<String> = entry
                .parts
                .iter()
                .filter_map(|part| match part {
                    MessagePart::Text { text, .. } => Some(text.clone()),
                    MessagePart::Error { message, .. } => Some(format!("[error] {message}")),
                    _ => None,
                })
                .collect();
            (entry.role, text.join(" "))
        })
        .collect()
}

#[tokio::test]
#[ignore = "runs a real CLI against a fake API on loopback; spends no quota"]
async fn a_real_cli_stopped_by_a_limit_resumes_after_the_reset() {
    let name = std::env::var("HALTERIO_TEST_HARNESS").unwrap_or_else(|_| "claude".into());
    let codex = name == "codex";
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_str().unwrap().to_owned();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let api = Arc::new(Api::default());
    let reset_at: DateTime<Utc> = Utc::now() + chrono::Duration::hours(2);
    *api.reset.lock().unwrap() = reset_at.timestamp();
    tokio::spawn(serve(listener, api.clone(), codex));

    // The CLI's config lives in the test's folder: no real login is read.
    let home = dir.path().join("cli-home");
    std::fs::create_dir_all(&home).unwrap();
    // On this process, for the CLI to inherit: a run's own `env` doesn't ride
    // the queued command. This binary holds one test, so nothing else reads it.
    let set = |key: &str, value: &str| unsafe { std::env::set_var(key, value) };
    let harness: Arc<dyn Harness> = if codex {
        std::fs::write(
            home.join("config.toml"),
            format!(
                "model = \"gpt-5.5\"\nmodel_provider = \"fake\"\n\
                 [model_providers.fake]\nname = \"Fake\"\n\
                 base_url = \"http://127.0.0.1:{port}/v1\"\nwire_api = \"responses\"\n\
                 env_key = \"FAKE_API_KEY\"\nrequest_max_retries = 0\n\
                 stream_max_retries = 0\n"
            ),
        )
        .unwrap();
        set("CODEX_HOME", &home.display().to_string());
        set("FAKE_API_KEY", "fake");
        Arc::new(CodexHarness::new())
    } else {
        set("CLAUDE_CONFIG_DIR", &home.display().to_string());
        set("ANTHROPIC_BASE_URL", &format!("http://127.0.0.1:{port}"));
        set("CLAUDE_CODE_OAUTH_TOKEN", "fake");
        set("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        Arc::new(ClaudeHarness::new())
    };
    let id = harness.id();
    let registry = HarnessRegistry::new();
    registry.register(harness);
    let core =
        EngineCore::assemble(&dir.path().join("engine"), Arc::new(registry), id, None).unwrap();
    core.limit_resume
        .set_reset_lookup(Arc::new(|_| Box::pin(async { None })));
    core.workspace
        .create_space("space", &core.device_id, &cwd, None, false)
        .unwrap();
    core.workspace
        .create_chat(CHAT, Some("space"), None, None, None)
        .unwrap();
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    core.workspace
        .set_chat_config(
            CHAT,
            &ChatConfig {
                account: None,
                harness: id,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
            },
        )
        .unwrap();

    let request = RunRequest {
        account: None,
        mcp: None,
        prompt: "Say hello.".into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.clone(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
        env: Default::default(),
    };
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request,
                message_id: "m-live".into(),
            },
        )
        .unwrap();

    let wait = || {
        core.sessions
            .session_status(CHAT)
            .and_then(|session| session.last_turn_outcome)
            .and_then(|outcome| outcome.limit)
    };
    let ended = tokio::time::timeout(Duration::from_secs(60), async {
        while wait().is_none() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    if ended.is_err() {
        let session = core.sessions.session_status(CHAT);
        panic!(
            "no limit stop: {session:?}\n{:#?}\nfake api saw {} turns",
            transcript(&core),
            api.turns()
        );
    }
    let stop = wait().unwrap();
    println!("{name}: stopped: {stop:?}");
    println!("{name}: transcript: {:#?}", transcript(&core));
    assert_eq!(stop.state, LimitWaitState::Waiting, "{stop:?}");
    let given = stop.resets_at.unwrap();
    assert_eq!(
        given.timestamp(),
        reset_at.timestamp(),
        "the provider's own reset"
    );

    let before = api.turns();
    core.limit_resume
        .review(reset_at - chrono::Duration::minutes(5), false)
        .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(api.turns(), before, "not before the reset");

    api.open.store(true, Ordering::Release);
    core.limit_resume
        .review(reset_at + chrono::Duration::minutes(1), false)
        .await;
    wait_for(
        || {
            transcript(&core)
                .iter()
                .any(|(_, text)| text.contains(REPLY))
        },
        "the resumed reply",
        90,
    )
    .await;
    wait_for(
        || {
            core.sessions
                .session_status(CHAT)
                .is_some_and(|session| session.status != SessionStatus::Working)
        },
        "the resumed turn to end",
        60,
    )
    .await;
    let transcript = transcript(&core);
    println!("{name}: transcript after: {transcript:#?}");
    assert_eq!(wait(), None);
    let users = transcript
        .iter()
        .filter(|(role, _)| *role == MessageRole::User)
        .count();
    assert_eq!(users, 1, "{transcript:#?}");
    core.shutdown().await;
}
