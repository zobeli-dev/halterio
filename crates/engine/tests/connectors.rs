//! Connectors (IM9, docs/design/connectors.md) end to end through the
//! engine: a connector saved as the Settings page saves it reaches an
//! ordinary session's Halterio MCP server as `<name>__<tool>`, not a session
//! in a project it is off in; its token never comes back in a view, never
//! crosses the account relay, and lands in no file but the owner-only
//! secrets file.
//!
//! The session is a real turn with a scripted harness: inside the run, the
//! agent's MCP server is built from the run's own `HALTERIO_CHAT_ID` and
//! lists its tools over the engine's RPC, as `halterio mcp` does. The
//! connector is a stub stdio MCP server written in `sh`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_doc::SessionCommandPayload;
use halterio_engine::{EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::automations::AutomationTool;
use halterio_proto::connectors::Connector;
use halterio_proto::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use halterio_rpc::methods;
use serde_json::json;

const DEVICE: &str = "dev-connectors";
const ON_SPACE: &str = "space-on";
const OFF_SPACE: &str = "space-off";
const ON_CHAT: &str = "chat-on";
const OFF_CHAT: &str = "chat-off";
const TOKEN: &str = "stub-token-6f1d0c9a";

/// Answers initialize and tools/list, and on tools/call says whether it
/// was started with the token.
const STUB: &str = r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"tool","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) if [ "${#STUB_TOKEN}" = 19 ]; then t=has-token; else t=no-token; fi
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$t" ;;
  esac
done"#;

/// What the agent saw in each run: its chat, its upstream tools, and what
/// `stub__tool` answered.
type Seen = Arc<Mutex<Vec<(String, Vec<String>, Option<String>)>>>;

#[derive(Clone)]
struct Agent {
    seen: Seen,
    rpc: Arc<Mutex<Option<Arc<dyn halterio_rpc::RpcService>>>>,
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Scripted agent"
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
        let mcp = request.mcp.clone().expect("the run carries the MCP server");
        // The token reaches the agent's MCP server only through its own
        // RPC, never through the harness's configuration.
        assert!(
            !format!("{request:?}").contains(TOKEN),
            "the run request carries the token"
        );
        let chat = mcp.env["HALTERIO_CHAT_ID"].clone();
        let service = self.rpc.lock().unwrap().clone().expect("the rig set it");
        let seen = self.seen.clone();
        let end = futures::stream::once(async move {
            let tools = Tools::new(Arc::new(Halterio::with_client(
                halterio_rpc::memory_client(service),
                Origin {
                    chat_id: Some(chat.clone()),
                    device_id: None,
                },
            )))
            .with_session_tools();
            let names: Vec<String> = tools
                .proxied_list()
                .await
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect();
            let answer = tools.proxied_call("stub__tool", json!({})).await.map(|r| {
                r["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            });
            seen.lock().unwrap().push((chat, names, answer));
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })
        });
        Ok(end.boxed())
    }
}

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

fn stub_connector(token: &str) -> Connector {
    Connector {
        tool: AutomationTool {
            kind: "custom".into(),
            name: "stub".into(),
            command: "sh".into(),
            args: vec!["-c".into(), STUB.into()],
            env: BTreeMap::from([("STUB_TOKEN".to_string(), token.to_string())]),
            ready: false,
        },
        enabled: true,
        off_projects: vec![OFF_SPACE.into()],
    }
}

fn files_containing(root: &std::path::Path, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path)
                && bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
            {
                found.push(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connector_reaches_every_session_but_where_it_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("device-id"), DEVICE).unwrap();
    let agent = Agent {
        seen: Arc::default(),
        rpc: Arc::default(),
    };
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(agent.clone()));
    let core = EngineCore::assemble(&data, Arc::new(registry), HarnessId::Mock, None).unwrap();
    // Runs carry the Halterio MCP server only when a port is served;
    // nothing dials it here (the agent uses the in-memory client).
    core.sessions.set_ipc_port(27698);
    *agent.rpc.lock().unwrap() = Some(core.rpc_service());
    for (space, chat) in [(ON_SPACE, ON_CHAT), (OFF_SPACE, OFF_CHAT)] {
        // One project per folder.
        let folder = tmp.path().join(space);
        std::fs::create_dir_all(&folder).unwrap();
        core.workspace
            .create_space(
                space,
                &core.device_id,
                folder.to_str().unwrap(),
                None,
                false,
            )
            .unwrap();
        core.workspace
            .create_chat(chat, Some(space), None, None, None)
            .unwrap();
        core.workspace.rename_chat(chat, "Connectors").unwrap();
    }

    // The account relay never takes a token, nor hands one out.
    let relay = halterio_rpc::memory_client(core.relay_service());
    let refused = relay
        .call(
            methods::SAVE_CONNECTOR,
            json!({ "connector": stub_connector(TOKEN) }),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("end-to-end encrypted"),
        "{refused}"
    );
    assert!(!refused.to_string().contains(TOKEN));

    // Saved as the Settings page saves it.
    let app = halterio_rpc::memory_client(core.rpc_service());
    let saved = app
        .call(
            methods::SAVE_CONNECTOR,
            json!({ "connector": stub_connector(TOKEN) }),
        )
        .await
        .unwrap();
    assert!(!saved.to_string().contains(TOKEN), "{saved}");
    assert_eq!(saved["connectors"][0]["ready"], true);
    let listed = relay
        .call(methods::LIST_CONNECTORS, json!({}))
        .await
        .unwrap();
    assert_eq!(listed["connectors"][0]["name"], "stub");
    assert!(!listed.to_string().contains(TOKEN), "{listed}");
    let refused = relay
        .call(
            methods::GET_SESSION_CONNECTORS,
            json!({ "chatId": ON_CHAT }),
        )
        .await
        .unwrap_err();
    assert!(!refused.to_string().contains(TOKEN), "{refused}");
    let refused = relay
        .call(
            methods::GET_AUTOMATION_RUN_TOOLS,
            json!({ "chatId": ON_CHAT }),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("end-to-end encrypted"),
        "{refused}"
    );

    // A turn in each project.
    for chat in [ON_CHAT, OFF_CHAT] {
        core.doc_host
            .queue_command(
                chat,
                SessionCommandPayload::Run {
                    request: run_request("Use the stub"),
                    message_id: format!("{chat}-m1"),
                },
            )
            .unwrap();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while agent.seen.lock().unwrap().len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the runs didn't finish"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let seen: BTreeMap<String, (Vec<String>, Option<String>)> = agent
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(chat, names, answer)| (chat.clone(), (names.clone(), answer.clone())))
        .collect();
    assert_eq!(seen[ON_CHAT].0, vec!["stub__tool"]);
    assert_eq!(seen[ON_CHAT].1.as_deref(), Some("has-token"));
    assert!(seen[OFF_CHAT].0.is_empty(), "{:?}", seen[OFF_CHAT]);
    assert_eq!(seen[OFF_CHAT].1, None);

    // Turned off: a new session doesn't get it, and its token stays.
    let mut off = stub_connector("");
    off.enabled = false;
    let saved = app
        .call(methods::SAVE_CONNECTOR, json!({ "connector": off }))
        .await
        .unwrap();
    assert_eq!(saved["connectors"][0]["ready"], true);
    let servers = app
        .call(
            methods::GET_SESSION_CONNECTORS,
            json!({ "chatId": ON_CHAT }),
        )
        .await
        .unwrap();
    assert_eq!(servers["servers"], json!([]));

    // Nothing but the owner-only secrets file ever held the token: not the
    // list, a session doc, a journal or the workspace.
    let holders = files_containing(&data, TOKEN);
    assert_eq!(holders.len(), 1, "{holders:?}");
    assert!(
        holders[0].ends_with("connector-secrets.json"),
        "{holders:?}"
    );
}
