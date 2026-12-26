//! Cloud sandboxes the way an agent reaches them (review findings 1 and 4):
//! `halterio mcp`'s tools over IPC with the agent-scoped token, served as
//! `Caller::Agent` and held to `agent_scope`. The tools are listed, a run
//! goes through, another session's chat is refused, and a Read only
//! session's run changes nothing in its folder.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use halterio_engine::EngineCore;
use halterio_engine::cloud_sandbox::edge::{
    Action, Activity, CreateSandbox, EdgeError, Pairing, SandboxEdge,
};
use halterio_engine::cloud_sandbox::exec::Runs;
use halterio_engine::cloud_sandbox::link::InProcess;
use halterio_engine::cloud_sandbox::side::SandboxSide;
use halterio_engine::cloud_sandbox::{CloudSandboxes, EdgeSource, Timing};
use halterio_engine::registry::HarnessRegistry;
use halterio_mcp::{Halterio, Origin, Tools};
use halterio_proto::HarnessId;
use halterio_proto::cloud_sandbox::{
    CloudSandboxList, SandboxNeeds, SandboxPort, SandboxSize, SandboxView,
};
use halterio_rpc::methods;
use serde_json::{Value, json};

/// An edge with one ready sandbox per session.
#[derive(Clone, Default)]
struct Edge {
    views: Arc<Mutex<Vec<SandboxView>>>,
}

#[async_trait]
impl SandboxEdge for Edge {
    async fn offers_provider(&self) -> Result<bool, EdgeError> {
        Ok(true)
    }

    async fn list(&self) -> Result<CloudSandboxList, EdgeError> {
        Ok(CloudSandboxList {
            sandboxes: self.views.lock().unwrap().clone(),
            limit: 2,
            available: true,
            ..Default::default()
        })
    }

    async fn create(&self, body: &CreateSandbox) -> Result<SandboxView, EdgeError> {
        let mut views = self.views.lock().unwrap();
        if let Some(view) = views.iter().find(|v| v.session_id == body.session_id) {
            return Ok(view.clone());
        }
        let view = SandboxView {
            id: format!("sb-{}", views.len() + 1),
            session_id: body.session_id.clone(),
            host_device_id: body.host_device_id.clone(),
            state: "ready".into(),
            machine: "default".into(),
            size: SandboxSize {
                id: "default".into(),
                vcpu: 4,
                memory_gb: 8.0,
                price: None,
            },
            ..Default::default()
        };
        views.push(view.clone());
        Ok(view)
    }

    async fn action(&self, id: &str, _action: Action) -> Result<SandboxView, EdgeError> {
        Ok(self.get(id).await?.unwrap())
    }

    async fn resize(&self, id: &str, _needs: &SandboxNeeds) -> Result<SandboxView, EdgeError> {
        Ok(self.get(id).await?.unwrap())
    }

    async fn pair(&self, _id: &str, _device_id: &str) -> Result<Pairing, EdgeError> {
        unreachable!("the in-process sandbox never pairs")
    }

    async fn activity(&self, _id: &str, _activity: &Activity) -> Result<(), EdgeError> {
        Ok(())
    }

    async fn port(&self, id: &str, port: u16) -> Result<SandboxPort, EdgeError> {
        Ok(SandboxPort {
            port,
            url: format!("https://{id}-{port}.boat.test"),
        })
    }

    async fn screen(
        &self,
        _id: &str,
        _view: &str,
        _theme: Option<&str>,
    ) -> Result<Value, EdgeError> {
        Ok(json!({}))
    }

    async fn delete(&self, id: &str) -> Result<(), EdgeError> {
        self.views.lock().unwrap().retain(|v| v.id != id);
        Ok(())
    }
}

struct Source(Edge);

impl EdgeSource for Source {
    fn edge(&self) -> Result<Arc<dyn SandboxEdge>, String> {
        Ok(Arc::new(self.0.clone()))
    }

    fn is_cloud_computer(&self) -> bool {
        true
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

/// The tools an agent in `chat` gets through its own token.
async fn agent_tools(url: &str, token: &str, chat: &str) -> (Tools, Arc<halterio_rpc::RpcClient>) {
    let client = halterio_rpc::connect_ws(url, Some(token)).await.unwrap();
    let raw = Arc::new(halterio_rpc::connect_ws(url, Some(token)).await.unwrap());
    let origin = Origin {
        chat_id: Some(chat.to_string()),
        device_id: None,
    };
    (
        Tools::new(Arc::new(Halterio::with_client(client, origin))),
        raw,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agents_own_token_reaches_its_sessions_sandbox_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let mut core = EngineCore::assemble(
        &data,
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);

    let local = halterio_rpc::memory_client(core.rpc_service());
    let space = uuid::Uuid::new_v4().to_string();
    local
        .call(
            methods::MUTATE,
            json!({"op": "createSpace", "spaceId": space, "deviceId": core.device_id,
                "path": repo.to_string_lossy()}),
        )
        .await
        .unwrap();
    for (chat, sandbox) in [
        ("mine", "workspace-write"),
        ("other", "workspace-write"),
        ("reader", "read-only"),
    ] {
        local
            .call(
                methods::MUTATE,
                json!({"op": "createChat", "chatId": chat, "spaceId": space, "deviceId": core.device_id,
                    "config": {"harness": "mock", "model": "mock-1", "reasoning": null, "sandbox": sandbox}}),
            )
            .await
            .unwrap();
    }

    // The engine's own sessions, a fake edge, the sandbox in process.
    let side = tempfile::tempdir().unwrap();
    core.cloud_sandboxes = CloudSandboxes::with_timing(
        &data,
        &core.device_id,
        core.cloud_sandbox_sessions(),
        Arc::new(Source(Edge::default())),
        Arc::new(InProcess::new(SandboxSide::at(
            side.path().to_path_buf(),
            Runs::default().plain(),
        ))),
        Timing {
            poll: Duration::from_millis(20),
            ready_wait: Duration::from_secs(5),
            activity_every: Duration::from_secs(5),
            reconnect_for: Duration::from_secs(2),
            state_every: Duration::from_secs(1),
            ..Default::default()
        },
    );

    // IPC as the engine serves it: the full token and the agent's.
    let full = halterio_rpc::ipc_auth::generate_proving_token().unwrap();
    let agent = halterio_rpc::ipc_auth::generate_proving_token().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let service: Arc<dyn halterio_rpc::RpcService> = core.rpc_service();
    tokio::spawn(halterio_rpc::serve_ws_listener_scoped(
        listener,
        service,
        full,
        Some(agent.clone()),
    ));

    let (tools, raw) = agent_tools(&url, &agent, "mine").await;
    let names: Vec<&str> = tools.sandbox_list().await.iter().map(|t| t.name).collect();
    assert!(
        names.contains(&"sandbox_run") && names.contains(&"sandbox_status"),
        "{names:?}"
    );

    let result = tools
        .call(
            "sandbox_run",
            json!({ "command": "cat a.txt; echo two > b.txt" }),
        )
        .await
        .unwrap();
    assert_eq!(result["exitCode"], 0, "{result}");
    assert_eq!(result["output"], "one\n");
    assert_eq!(result["patch"], "applied");
    assert_eq!(
        std::fs::read_to_string(repo.join("b.txt")).unwrap(),
        "two\n"
    );
    let status = tools.call("sandbox_status", json!({})).await.unwrap();
    assert_eq!(status["runs"][0]["id"], result["runId"]);

    // Another session's chat, named outright, is refused before anything
    // runs; so is a call that doesn't say whose it is.
    let refused = raw
        .call(
            methods::CLOUD_SANDBOX_RUN,
            json!({ "chatId": "other", "command": "touch pwned", "agentOrigin": { "chatId": "mine" } }),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("own session’s sandbox"), "{refused}");
    let refused = raw
        .call(methods::CLOUD_SANDBOX_RUNS, json!({ "chatId": "other" }))
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("couldn’t tell which session"), "{refused}");
    // The person's own sandbox calls stay the person's.
    for method in [
        methods::CLOUD_SANDBOX_PATCH,
        methods::SET_CLOUD_SANDBOX_SETTINGS,
        methods::CLOUD_SANDBOXES,
    ] {
        let refused = raw
            .call(
                method,
                json!({ "chatId": "mine", "action": "apply", "agentOrigin": { "chatId": "mine" } }),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("Only the person"), "{method}: {refused}");
    }
    assert!(!repo.join("pwned").exists());
    assert!(core.cloud_sandboxes.record("other").is_none());

    // A Read only session runs, and nothing comes back.
    let (reader, _) = agent_tools(&url, &agent, "reader").await;
    let result = reader
        .call(
            "sandbox_run",
            json!({ "command": "echo changed > a.txt; cat a.txt" }),
        )
        .await
        .unwrap();
    assert_eq!(result["output"], "changed\n");
    assert_eq!(result["patch"], "skipped");
    assert!(
        result["next"].as_str().unwrap().contains("Read only"),
        "{result}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\n"
    );
}
