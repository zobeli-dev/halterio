//! A session's upstream MCP servers: an automation run's tools
//! (docs/design/automations.md, Tools), the servers the person added to the
//! automation (Slack, Linear, …), and the computer's connectors (IM9,
//! docs/design/connectors.md), which every session gets. This server starts
//! them for the agent and offers their tools as `<server>__<tool>`, so every
//! harness gets them the same way and their secrets never reach the
//! harness's own configuration.
//!
//! The servers start in the background when this server does; `tools/list`
//! waits for them (bounded; half a second for a client that lists again
//! after a change, as Codex does), and one that fails to start is left out. One
//! that comes up after a `tools/list` was answered is announced with
//! `notifications/tools/list_changed`, so the harness asks again.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::halterio::Halterio;

/// How long a server may take to come up (npx may install), and how long an
/// automation run's `tools/list` waits for the run's own tools.
const START_WAIT: Duration = Duration::from_secs(90);
/// How long any `tools/list` waits for the computer's connectors, in a
/// session or an automation run alike. One that comes up later is announced
/// with `notifications/tools/list_changed`.
const SESSION_LIST_WAIT: Duration = Duration::from_secs(5);
/// How long `tools/list` waits for anything when the client asks again
/// after `notifications/tools/list_changed` ([`RELISTS_ENV`]): under the
/// second Codex gives its servers before a turn's first request, which
/// otherwise goes out without any of this server's tools.
const RELIST_WAIT: Duration = Duration::from_millis(500);
/// Set by a harness whose client lists the tools again once told they
/// changed (Codex, with `features.mcp_tool_list_changed`).
const RELISTS_ENV: &str = "HALTERIO_MCP_RELISTS";
const CALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const SEPARATOR: &str = "__";
const PROTOCOL: &str = "2025-06-18";

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

struct Upstream {
    name: String,
    tools: Vec<Value>,
    writer: mpsc::Sender<String>,
    pending: Pending,
    next: AtomicU64,
    _child: tokio::process::Child,
}

impl Upstream {
    async fn start(server: &halterio_proto::McpServer) -> anyhow::Result<Self> {
        let mut cmd = tokio::process::Command::new(&server.command);
        cmd.args(&server.args)
            .envs(&server.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.as_std_mut().creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("{} didn't start ({})", server.name, server.command))?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let (writer, mut lines_out) = mpsc::channel::<String>(64);
        tokio::spawn(async move {
            while let Some(line) = lines_out.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let pending: Pending = Arc::default();
        let reader_pending = pending.clone();
        let reply = writer.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let id = message.get("id").and_then(Value::as_u64);
                let is_request = message.get("method").is_some();
                match (id, is_request) {
                    // The server asks us something (roots, sampling): we offer nothing.
                    (_, true) if message.get("id").is_some() => {
                        let _ = reply
                            .send(
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": message["id"],
                                    "error": { "code": -32601, "message": "not supported" },
                                })
                                .to_string(),
                            )
                            .await;
                    }
                    (Some(id), false) => {
                        let waiter = reader_pending
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(&id);
                        if let Some(waiter) = waiter {
                            let _ = waiter.send(message);
                        }
                    }
                    _ => {}
                }
            }
            // The server exited: fail everything still waiting.
            reader_pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        });
        let mut upstream = Self {
            name: server.name.clone(),
            tools: Vec::new(),
            writer,
            pending,
            next: AtomicU64::new(1),
            _child: child,
        };
        upstream
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": {},
                    "clientInfo": { "name": "halterio", "version": env!("CARGO_PKG_VERSION") },
                }),
                START_WAIT,
            )
            .await?;
        upstream
            .notify("notifications/initialized", json!({}))
            .await;
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let page = upstream.request("tools/list", params, START_WAIT).await?;
            upstream
                .tools
                .extend(page["tools"].as_array().cloned().unwrap_or_default());
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(upstream)
    }

    async fn notify(&self, method: &str, params: Value) {
        let _ = self
            .writer
            .send(json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string())
            .await;
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, tx);
        self.writer
            .send(
                json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
                    .to_string(),
            )
            .await
            .map_err(|_| anyhow::anyhow!("{} stopped", self.name))?;
        let reply = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| anyhow::anyhow!("{} didn't answer {method}", self.name))?
            .map_err(|_| anyhow::anyhow!("{} stopped", self.name))?;
        if let Some(error) = reply.get("error") {
            bail!(
                "{}: {}",
                self.name,
                error["message"].as_str().unwrap_or("error")
            );
        }
        Ok(reply["result"].clone())
    }
}

/// The session's upstream servers: an automation run's own tools, then the
/// computer's connectors (IM9). Each starts on its own in the background;
/// those that are up are listed, so a slow one never holds the rest back.
pub struct Proxy {
    halterio: Arc<Halterio>,
    ready: Mutex<Vec<Arc<Upstream>>>,
    /// Flips to `true` once the automation run's own servers have started
    /// or failed (at once outside a run).
    run_settled: watch::Receiver<bool>,
    /// Flips to `true` once every server has started or failed.
    settled: watch::Receiver<bool>,
    /// Set once a `tools/list` has been answered: a server that comes up
    /// after that changes the list the harness holds.
    listed: AtomicBool,
    /// Counts the list changes after a `tools/list` was answered.
    changes: watch::Sender<u64>,
    /// The client lists again after a change: `tools/list` answers with
    /// what's up within [`RELIST_WAIT`] and the rest are announced.
    relists: bool,
}

/// `<server>__<tool>`, within MCP's 64-character name limit.
fn exposed_name(server: &str, tool: &str) -> String {
    let mut name = format!("{server}{SEPARATOR}{tool}");
    name.truncate(64);
    name
}

/// An automation's own tools win over a connector of the same name.
fn merge(
    run: Vec<halterio_proto::McpServer>,
    connectors: Vec<halterio_proto::McpServer>,
) -> Vec<halterio_proto::McpServer> {
    let mut servers = run;
    for connector in connectors {
        if !servers.iter().any(|s| s.name == connector.name) {
            servers.push(connector);
        }
    }
    servers
}

impl Proxy {
    /// Start the session's servers. `in_run`: an automation run, whose own
    /// tools come first and whose `tools/list` may wait for them (npx
    /// installs). Connectors are waited for briefly everywhere, so a
    /// harness's own MCP start-up timeout never drops Halterio's tools
    /// because of a slow connector. A harness that sets [`RELISTS_ENV`]
    /// (Codex, which sends a turn's first request after about a second
    /// whatever is still listing) is answered within [`RELIST_WAIT`].
    pub fn new(halterio: Arc<Halterio>, in_run: bool) -> Arc<Self> {
        let relists = std::env::var_os(RELISTS_ENV).is_some_and(|v| !v.is_empty());
        Self::with_relists(halterio, in_run, relists)
    }

    /// [`Proxy::new`], saying whether the client lists again after a change.
    pub fn with_relists(halterio: Arc<Halterio>, in_run: bool, relists: bool) -> Arc<Self> {
        let (settle_run, run_settled) = watch::channel(false);
        let (settle, settled) = watch::channel(false);
        let proxy = Arc::new(Self {
            halterio,
            ready: Mutex::new(Vec::new()),
            run_settled,
            settled,
            listed: AtomicBool::new(false),
            changes: watch::channel(0).0,
            relists,
        });
        // Start them now so the agent's first tools/list rarely waits.
        let warm = proxy.clone();
        tokio::spawn(async move {
            let (run, connectors) = warm.servers(in_run).await;
            let start_all = |servers: Vec<halterio_proto::McpServer>| {
                let warm = warm.clone();
                async move {
                    futures::future::join_all(servers.iter().map(|server| warm.start_one(server)))
                        .await;
                }
            };
            let run_tools = async {
                start_all(run).await;
                let _ = settle_run.send(true);
            };
            futures::join!(run_tools, start_all(connectors));
            let _ = settle.send(true);
        });
        proxy
    }

    async fn start_one(&self, server: &halterio_proto::McpServer) {
        match tokio::time::timeout(START_WAIT, Upstream::start(server)).await {
            Ok(Ok(upstream)) => {
                self.ready
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(Arc::new(upstream));
                // Up after the harness got its list: tell it to ask again.
                if self.listed.load(Ordering::SeqCst) {
                    self.changes.send_modify(|n| *n += 1);
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(server = %server.name, error = %err, "mcp: a tool server didn't start");
            }
            Err(_) => {
                tracing::warn!(server = %server.name, "mcp: a tool server didn't start in time");
            }
        }
    }

    /// Ticks each time a server comes up after a `tools/list` was answered;
    /// the transport sends `notifications/tools/list_changed` for it.
    pub fn list_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// What to start: the run's tools (automation runs), then the
    /// connectors for this session's project, less those whose name the
    /// run's tools take. Neither list is ever logged: both carry tokens.
    async fn servers(
        &self,
        in_run: bool,
    ) -> (Vec<halterio_proto::McpServer>, Vec<halterio_proto::McpServer>) {
        let Some(chat) = self.halterio.origin().chat_id.clone() else {
            return (Vec::new(), Vec::new());
        };
        let fetch = |method: &'static str| {
            let chat = chat.clone();
            async move {
                match self.halterio.call(method, json!({ "chatId": chat })).await {
                    Ok(reply) => serde_json::from_value::<Vec<halterio_proto::McpServer>>(
                        reply["servers"].clone(),
                    )
                    .unwrap_or_default(),
                    Err(err) => {
                        tracing::warn!(error = %err, method, "mcp: no tool servers");
                        Vec::new()
                    }
                }
            }
        };
        let run = if in_run {
            fetch(halterio_rpc::methods::GET_AUTOMATION_RUN_TOOLS).await
        } else {
            Vec::new()
        };
        let connectors = fetch(halterio_rpc::methods::GET_SESSION_CONNECTORS).await;
        let run_count = run.len();
        let mut servers = merge(run, connectors);
        let connectors = servers.split_off(run_count);
        (servers, connectors)
    }

    /// Wait (at most `wait`) until every server started or failed.
    async fn settle(&self, wait: Duration) {
        let mut settled = self.settled.clone();
        let _ = tokio::time::timeout(wait, settled.wait_for(|done| *done)).await;
    }

    /// Wait (at most `wait`) until the run's own servers started or failed.
    async fn settle_run(&self, wait: Duration) {
        let mut settled = self.run_settled.clone();
        let _ = tokio::time::timeout(wait, settled.wait_for(|done| *done)).await;
    }

    fn upstreams(&self) -> Vec<Arc<Upstream>> {
        self.ready
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Every upstream tool that is up, renamed. Waits up to 90 s for an
    /// automation run's own tools, and at most 5 s more for connectors; for
    /// a client that lists again after a change, at most [`RELIST_WAIT`] in
    /// all.
    pub async fn list(&self) -> Vec<Value> {
        if self.relists {
            self.settle(RELIST_WAIT).await;
        } else {
            self.settle_run(START_WAIT).await;
            self.settle(SESSION_LIST_WAIT).await;
        }
        // Before the snapshot: a server that comes up after it is announced.
        self.listed.store(true, Ordering::SeqCst);
        self.upstreams()
            .iter()
            .flat_map(|u| {
                u.tools.iter().filter_map(move |tool| {
                    let name = tool["name"].as_str()?;
                    let mut tool = tool.clone();
                    tool["name"] = json!(exposed_name(&u.name, name));
                    Some(tool)
                })
            })
            .collect()
    }

    /// The upstream's raw `CallToolResult`, or `None` when `name` isn't ours.
    pub async fn call(&self, name: &str, arguments: Value) -> Option<Value> {
        let (server, _) = name.split_once(SEPARATOR)?;
        let find = || self.upstreams().into_iter().find(|u| u.name == server);
        let upstream = match find() {
            Some(upstream) => upstream,
            // Still starting: wait for it as a run's list would.
            None => {
                self.settle(START_WAIT).await;
                find()?
            }
        };
        let tool = upstream.tools.iter().find_map(|t| {
            let original = t["name"].as_str()?;
            (exposed_name(server, original) == name).then(|| original.to_string())
        })?;
        Some(
            match upstream
                .request(
                    "tools/call",
                    json!({ "name": tool, "arguments": arguments }),
                    CALL_TIMEOUT,
                )
                .await
            {
                Ok(result) => result,
                Err(err) => json!({
                    "content": [{ "type": "text", "text": format!("{err:#}") }],
                    "isError": true,
                }),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_prefixed_and_bounded() {
        assert_eq!(exposed_name("slack", "post_message"), "slack__post_message");
        assert_eq!(exposed_name("s", &"x".repeat(100)).len(), 64);
    }

    fn server(name: &str, command: &str) -> halterio_proto::McpServer {
        halterio_proto::McpServer {
            name: name.into(),
            command: command.into(),
            args: Vec::new(),
            env: Default::default(),
        }
    }

    #[test]
    fn an_automations_own_tool_wins_over_a_connector() {
        let merged = merge(
            vec![server("slack", "run-slack")],
            vec![server("slack", "connector-slack"), server("sentry", "s")],
        );
        let got: Vec<_> = merged
            .iter()
            .map(|s| (s.name.as_str(), s.command.as_str()))
            .collect();
        assert_eq!(got, vec![("slack", "run-slack"), ("sentry", "s")]);
    }

    /// Answers the two tool-server RPCs as the engine would.
    struct Engine {
        run: Vec<halterio_proto::McpServer>,
        connectors: Vec<halterio_proto::McpServer>,
        asked: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for Engine {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            assert_eq!(params["chatId"], "chat-1");
            self.asked.lock().unwrap().push(method.to_string());
            let servers = match method {
                halterio_rpc::methods::GET_AUTOMATION_RUN_TOOLS => &self.run,
                halterio_rpc::methods::GET_SESSION_CONNECTORS => &self.connectors,
                other => return Err(halterio_rpc::RpcError::UnknownMethod(other.into())),
            };
            halterio_rpc::RpcReply::value(&json!({ "servers": servers }))
        }
    }

    #[cfg(unix)]
    fn stub(name: &str, delay: &str) -> halterio_proto::McpServer {
        halterio_proto::McpServer {
            name: name.into(),
            command: "sh".into(),
            args: vec!["-c".into(), format!("sleep {delay}\n{STUB}")],
            env: Default::default(),
        }
    }

    #[cfg(unix)]
    fn halterio(engine: Arc<Engine>) -> Arc<Halterio> {
        Arc::new(Halterio::with_client(
            halterio_rpc::memory_client(engine),
            crate::halterio::Origin {
                chat_id: Some("chat-1".into()),
                device_id: None,
            },
        ))
    }

    /// An ordinary session lists the connectors that are up within a few
    /// seconds, so a harness's start-up timeout never drops Halterio's own
    /// tools; a slow one is still callable once it is up.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_connector_never_holds_a_sessions_list() {
        let engine = Arc::new(Engine {
            run: vec![stub("ignored", "0")],
            connectors: vec![stub("fast", "0"), stub("slow", "8")],
            asked: Mutex::default(),
        });
        let proxy = Proxy::new(halterio(engine.clone()), false);
        let started = std::time::Instant::now();
        let listed: Vec<String> = proxy
            .list()
            .await
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert!(started.elapsed() < Duration::from_secs(7), "{:?}", started.elapsed());
        assert_eq!(listed, vec!["fast__echo"]);
        // Not an automation run: its tools aren't asked for.
        assert_eq!(
            *engine.asked.lock().unwrap(),
            vec![halterio_rpc::methods::GET_SESSION_CONNECTORS]
        );
        // The harness holds a list without the slow one, so it is told the
        // list changed once that one is up, and the next list has it.
        let mut changes = proxy.list_changes();
        assert_eq!(*changes.borrow_and_update(), 0);
        tokio::time::timeout(Duration::from_secs(20), changes.changed())
            .await
            .expect("list_changed once the slow connector is up")
            .unwrap();
        let mut listed: Vec<String> = proxy
            .list()
            .await
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        listed.sort();
        assert_eq!(listed, vec!["fast__echo", "slow__echo"]);
        let called = proxy.call("slow__echo", json!({})).await.unwrap();
        assert_eq!(called["content"][0]["text"], "pong");
        assert!(proxy.call("other__echo", json!({})).await.is_none());
    }

    /// A client that lists again after a change (Codex) gets an answer well
    /// within the second it waits, and is told when the rest come up, an
    /// automation run's own tools included.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_client_that_relists_is_answered_at_once() {
        let engine = Arc::new(Engine {
            run: vec![stub("own", "2")],
            connectors: vec![stub("fast", "0"), stub("slow", "3")],
            asked: Mutex::default(),
        });
        let proxy = Proxy::with_relists(halterio(engine), true, true);
        let names = |tools: Vec<Value>| {
            let mut names: Vec<String> = tools
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect();
            names.sort();
            names
        };
        let started = std::time::Instant::now();
        let listed = names(proxy.list().await);
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        assert_eq!(listed, vec!["fast__echo"]);
        let mut changes = proxy.list_changes();
        tokio::time::timeout(Duration::from_secs(20), async {
            while proxy.upstreams().len() < 3 {
                changes.changed().await.unwrap();
            }
        })
        .await
        .expect("list_changed as the others come up");
        assert_eq!(
            names(proxy.list().await),
            vec!["fast__echo", "own__echo", "slow__echo"]
        );
    }

    /// No list was answered yet: a server coming up changes nothing the
    /// harness holds, so nothing is announced.
    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_announced_before_the_first_list() {
        let engine = Arc::new(Engine {
            run: Vec::new(),
            connectors: vec![stub("fast", "0")],
            asked: Mutex::default(),
        });
        let proxy = Proxy::new(halterio(engine), false);
        let changes = proxy.list_changes();
        proxy.settle(Duration::from_secs(10)).await;
        assert_eq!(proxy.upstreams().len(), 1);
        assert!(!changes.has_changed().unwrap());
    }

    /// An automation run waits for its own slow tools, but a slow connector
    /// costs it no more than it costs a session (Codex drops an MCP server
    /// that takes 10 s, report_result with it).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_connector_never_holds_an_automation_runs_list() {
        let engine = Arc::new(Engine {
            run: vec![stub("own", "1")],
            connectors: vec![stub("slow", "12")],
            asked: Mutex::default(),
        });
        let proxy = Proxy::new(halterio(engine), true);
        let started = std::time::Instant::now();
        let listed: Vec<String> = proxy
            .list()
            .await
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert!(started.elapsed() < Duration::from_secs(9), "{:?}", started.elapsed());
        assert_eq!(listed, vec!["own__echo"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_automation_run_gets_its_tools_and_the_connectors() {
        let engine = Arc::new(Engine {
            run: vec![stub("slack", "0")],
            connectors: vec![stub("slack", "0"), stub("stub", "0")],
            asked: Mutex::default(),
        });
        let proxy = Proxy::new(halterio(engine), true);
        let mut listed: Vec<String> = proxy
            .list()
            .await
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        listed.sort();
        assert_eq!(listed, vec!["slack__echo", "stub__echo"]);
    }

    /// A tiny MCP server in a shell script: answers initialize, tools/list
    /// and tools/call by echoing.
    #[cfg(unix)]
    const STUB: &str = r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong"}]}}\n' "$id" ;;
  esac
done"#;

    #[cfg(unix)]
    #[tokio::test]
    async fn talks_to_a_stdio_server() {
        let script = r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong"}]}}\n' "$id" ;;
  esac
done"#;
        let server = halterio_proto::McpServer {
            name: "demo".into(),
            command: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: Default::default(),
        };
        let upstream = Upstream::start(&server).await.unwrap();
        assert_eq!(upstream.tools[0]["name"], "echo");
        let result = upstream
            .request(
                "tools/call",
                json!({ "name": "echo" }),
                Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(result["content"][0]["text"], "pong");
    }
}
