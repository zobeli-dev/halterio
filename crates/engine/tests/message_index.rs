//! Message search (IM5, docs/design/message-search.md) in a real engine: a
//! finished turn's text is found by `SearchMessages`, reasoning and tool
//! output aren't, a session in the trash isn't returned until it's restored,
//! Delete now removes its rows, and a restart backfills from the snapshots,
//! rebuilding a deleted index file.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::json;

use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::message_search::{MessageAuthor, SearchMessagesResponse};
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, ToolCall,
};
use halterio_rpc::methods;

/// Thinks, says something, runs a tool, and is done.
struct Replier;

#[async_trait]
impl Harness for Replier {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Replier"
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
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let tool = uuid::Uuid::new_v4().to_string();
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "replier".into(),
                assistant_message_id: uuid::Uuid::new_v4().to_string(),
            }),
            Ok(AgentEvent::ReasoningDelta {
                text: "zanzibarthought about it".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "The staging deploy uses blue green switching.".into(),
            }),
            Ok(AgentEvent::ToolCall {
                id: tool.clone(),
                call: ToolCall::Unknown {
                    name: "Bash".into(),
                    input: None,
                },
            }),
            Ok(AgentEvent::ToolResult {
                id: tool,
                is_error: false,
                output: Some("quixotictooloutput".into()),
                diff: None,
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

fn assemble(data: &std::path::Path) -> EngineCore {
    // Tests don't wait the ten seconds the app gives boot.
    // SAFETY: every test of this binary sets the same value.
    unsafe { std::env::set_var("HALTERIO_MESSAGE_INDEX_DELAY_MS", "0") };
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Replier));
    EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

async fn wait_until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done().await {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn search(client: &halterio_rpc::RpcClient, query: &str) -> SearchMessagesResponse {
    client
        .call_as(methods::SEARCH_MESSAGES, json!({ "query": query }))
        .await
        .expect("SearchMessages answers")
}

/// A session in a new project that ran one turn of `prompt`.
async fn one_turn(core: &EngineCore, client: &halterio_rpc::RpcClient, cwd: &std::path::Path, prompt: &str) -> String {
    let space = uuid::Uuid::new_v4().to_string();
    client
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
                "path": cwd.to_string_lossy()}),
        )
        .await
        .unwrap();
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
            prompt: prompt.into(),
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
    chat
}

/// The first file called `name` under `dir`.
fn find(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_turn_is_found_and_leaves_with_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let core = assemble(&dir.path().join("data"));
    let client = halterio_rpc::memory_client(core.rpc_service());
    let chat = one_turn(&core, &client, &cwd, "How do we ship to production?").await;

    // Indexed once the run went idle: the reply and the prompt both.
    wait_until("the reply was never indexed", async || {
        search(&client, "staging blue").await.hits.len() == 1
    })
    .await;
    let found = search(&client, "stag gree").await;
    assert_eq!(found.hits.len(), 1, "words match as prefixes");
    let hit = &found.hits[0];
    assert_eq!(hit.chat_id, chat);
    assert_eq!(hit.author, MessageAuthor::Assistant);
    assert!(hit.snippet.contains("staging deploy"), "{hit:?}");
    let marked: Vec<&str> = hit
        .ranges
        .iter()
        .map(|(start, end)| &hit.snippet[*start as usize..*end as usize])
        .collect();
    assert_eq!(marked, ["staging", "green"]);
    let prompt = search(&client, "production").await;
    assert_eq!(prompt.hits.len(), 1);
    assert_eq!(prompt.hits[0].author, MessageAuthor::User);
    assert!(!prompt.indexing, "the backfill is done");

    // Thinking and tool output aren't message text.
    assert!(search(&client, "zanzibarthought").await.hits.is_empty());
    assert!(search(&client, "quixotictooloutput").await.hits.is_empty());
    // One letter, or punctuation alone, finds nothing rather than everything.
    assert!(search(&client, "-- *").await.hits.is_empty());

    // In the trash it isn't a result; restored, it is again.
    client
        .call(methods::MUTATE, json!({"op": "trashChat", "chatId": chat}))
        .await
        .unwrap();
    assert!(search(&client, "staging").await.hits.is_empty());
    client
        .call(methods::MUTATE, json!({"op": "restoreChat", "chatId": chat}))
        .await
        .unwrap();
    assert_eq!(search(&client, "staging").await.hits.len(), 1);

    // Delete now takes its rows with it.
    let index = core.doc_host.message_index().expect("assembled").clone();
    assert!(index.stamp(&chat).unwrap().is_some());
    client
        .call(methods::MUTATE, json!({"op": "trashChat", "chatId": chat}))
        .await
        .unwrap();
    client
        .call(methods::MUTATE, json!({"op": "purgeChat", "chatId": chat}))
        .await
        .unwrap();
    wait_until("Delete now left the rows", async || {
        index.stamp(&chat).unwrap().is_none()
    })
    .await;
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_backfills_from_snapshots_and_rebuilds_a_deleted_index() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let data = dir.path().join("data");
    let chat = {
        let core = assemble(&data);
        let client = halterio_rpc::memory_client(core.rpc_service());
        let chat = one_turn(&core, &client, &cwd, "Where is the nightly report?").await;
        wait_until("the turn didn't finish", async || {
            core.workspace
                .chat(&chat)
                .ok()
                .flatten()
                .is_some_and(|row| row.last_message_at.is_some())
                && !core.sessions.turn_in_flight(&chat)
        })
        .await;
        core.shutdown().await;
        chat
    };
    // The index is a cache: without it, the next start makes it again.
    let index_file = find(&data, "search.db").expect("the index file exists");
    std::fs::remove_file(&index_file).unwrap();

    let core = assemble(&data);
    let client = halterio_rpc::memory_client(core.rpc_service());
    wait_until("the backfill didn't find the session", async || {
        let found = search(&client, "nightly report").await;
        !found.indexing && found.hits.iter().any(|hit| hit.chat_id == chat)
    })
    .await;
    // An unchanged snapshot isn't read again.
    let index = core.doc_host.message_index().unwrap().clone();
    let again = tokio::task::spawn_blocking({
        let chat = chat.clone();
        move || index.index_snapshot(&chat)
    })
    .await
    .unwrap();
    assert_eq!(again, Ok(false));
    core.shutdown().await;
}
