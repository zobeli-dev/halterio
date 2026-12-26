//! Cloud sandboxes over a real Direct Link (docs/design/cloud-sandboxes.md):
//! a second engine on loopback plays the sandbox, a fake edge opens and
//! approves its pairing offer the way the edge's `…/pair` will, and the
//! host's manager pairs, syncs, runs and brings the changes back through
//! `DirectLinks`, with the sandbox engine's scope checks in the way.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use halterio_engine::EngineCore;
use halterio_engine::cloud_sandbox::edge::{
    Action, Activity, CreateSandbox, EdgeError, Pairing, SandboxEdge,
};
use halterio_engine::cloud_sandbox::link::DirectLinks;
use halterio_engine::cloud_sandbox::{
    CloudSandboxes, EdgeSource, RunParams, SessionFolder, Sessions, Timing,
};
use halterio_engine::registry::HarnessRegistry;
use halterio_proto::HarnessId;
use halterio_proto::cloud_sandbox::{
    CloudSandboxList, PatchOutcome, SandboxNeeds, SandboxPort, SandboxSize, SandboxView,
    SessionSandbox,
};
use halterio_rpc::{RpcClient, methods};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(60);

/// The sandbox: an engine with remote access on loopback.
struct SandboxEngine {
    _dir: tempfile::TempDir,
    core: EngineCore,
    local: Arc<RpcClient>,
    addr: String,
}

impl SandboxEngine {
    async fn start() -> SandboxEngine {
        let dir = tempfile::tempdir().unwrap();
        let core = EngineCore::assemble(
            &dir.path().join("data"),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .expect("engine core assembles");
        // An ordinary engine plays the sandbox: its sandbox RPCs answer
        // only when told to (a real one has HALTERIO_CLOUD_SANDBOX).
        core.sandbox_side.act_as_sandbox();
        core.start_remote_access().await;
        let local = Arc::new(halterio_rpc::memory_client(core.rpc_service()));
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let status = local
            .call(
                methods::SET_REMOTE_ACCESS,
                json!({ "enabled": true, "bind": "127.0.0.1", "port": port }),
            )
            .await
            .unwrap();
        let addr = status["addresses"][0].as_str().unwrap().to_string();
        SandboxEngine {
            _dir: dir,
            core,
            local,
            addr,
        }
    }
}

/// The edge: one sandbox, ready at once, whose pairing offer is opened on
/// the sandbox engine and approved with `scopes`.
#[derive(Clone)]
struct Edge {
    sandbox: Arc<SandboxEngineHandle>,
    scopes: Vec<&'static str>,
    view: Arc<Mutex<Option<SandboxView>>>,
    pairings: Arc<Mutex<u32>>,
}

struct SandboxEngineHandle {
    local: Arc<RpcClient>,
    addr: String,
    device_id: String,
}

#[async_trait]
impl SandboxEdge for Edge {
    async fn offers_provider(&self) -> Result<bool, EdgeError> {
        Ok(true)
    }

    async fn list(&self) -> Result<CloudSandboxList, EdgeError> {
        Ok(CloudSandboxList {
            sandboxes: self.view.lock().unwrap().iter().cloned().collect(),
            limit: 2,
            available: true,
            ..Default::default()
        })
    }

    async fn create(&self, body: &CreateSandbox) -> Result<SandboxView, EdgeError> {
        let view = SandboxView {
            id: "sb-1".into(),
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
            address: Some(self.sandbox.addr.clone()),
            device_id: Some(self.sandbox.device_id.clone()),
            ..Default::default()
        };
        *self.view.lock().unwrap() = Some(view.clone());
        Ok(view)
    }

    async fn action(&self, _id: &str, _action: Action) -> Result<SandboxView, EdgeError> {
        Ok(self.view.lock().unwrap().clone().unwrap())
    }

    async fn resize(&self, _id: &str, _needs: &SandboxNeeds) -> Result<SandboxView, EdgeError> {
        Ok(self.view.lock().unwrap().clone().unwrap())
    }

    async fn pair(&self, _id: &str, _device_id: &str) -> Result<Pairing, EdgeError> {
        *self.pairings.lock().unwrap() += 1;
        let local = self.sandbox.local.clone();
        let ticket = local
            .call(methods::BEGIN_PAIRING, json!({}))
            .await
            .map_err(|e| EdgeError::other(e.to_string()))?;
        let scopes = self.scopes.clone();
        tokio::spawn(async move {
            let mut requests = local
                .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
                .await
                .unwrap();
            while let Some(view) = requests.recv().await {
                if !view["pending"].is_null() {
                    local
                        .call(
                            methods::APPROVE_PAIRING,
                            json!({ "requestId": view["pending"]["requestId"], "scopes": scopes }),
                        )
                        .await
                        .unwrap();
                    break;
                }
            }
        });
        Ok(Pairing {
            link: ticket["uri"].as_str().unwrap().to_string(),
            address: self.sandbox.addr.clone(),
            name: "Sandbox".into(),
        })
    }

    async fn activity(&self, _id: &str, _activity: &Activity) -> Result<(), EdgeError> {
        Ok(())
    }

    async fn port(&self, _id: &str, port: u16) -> Result<SandboxPort, EdgeError> {
        Ok(SandboxPort {
            port,
            url: format!("https://p-{port}.test"),
        })
    }

    async fn screen(&self, _: &str, _: &str, _: Option<&str>) -> Result<Value, EdgeError> {
        Ok(Value::Null)
    }

    async fn delete(&self, _id: &str) -> Result<(), EdgeError> {
        self.view.lock().unwrap().take();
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

struct OneSession {
    cwd: PathBuf,
    rows: Mutex<Vec<SessionSandbox>>,
}

impl Sessions for OneSession {
    fn folder(&self, _chat_id: &str) -> Result<SessionFolder, String> {
        Ok(SessionFolder {
            cwd: self.cwd.clone(),
            title: Some("Loopback".into()),
        })
    }

    fn write(&self, record: &SessionSandbox) {
        self.rows.lock().unwrap().push(record.clone());
    }

    fn clear(&self, _chat_id: &str) {}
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

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(dir.path().join("readme.txt"), "hello\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir
}

/// The host: its own data folder (identity, pairings) and manager.
fn host(edge: &Edge, cwd: &Path) -> (tempfile::TempDir, CloudSandboxes) {
    let data = tempfile::tempdir().unwrap();
    let manager = CloudSandboxes::with_timing(
        data.path(),
        "host-dev",
        Arc::new(OneSession {
            cwd: cwd.to_path_buf(),
            rows: Mutex::default(),
        }),
        Arc::new(Source(edge.clone())),
        Arc::new(DirectLinks::new(
            data.path().to_path_buf(),
            CloudSandboxes::links_file(data.path()),
            "host-dev".into(),
        )),
        Timing {
            poll: Duration::from_millis(50),
            ready_wait: Duration::from_secs(10),
            activity_every: Duration::from_secs(60),
            reconnect_for: Duration::from_secs(2),
            state_every: Duration::from_secs(1),
            ..Default::default()
        },
    );
    (data, manager)
}

async fn run(
    manager: &CloudSandboxes,
    command: &str,
) -> Result<halterio_proto::cloud_sandbox::SandboxRunResult, String> {
    tokio::time::timeout(
        WAIT,
        manager.run(RunParams {
            chat_id: "chat-1".into(),
            command: command.into(),
            ..Default::default()
        }),
    )
    .await
    .expect("the run finished in time")
}

#[tokio::test]
async fn a_run_pairs_syncs_and_brings_changes_back_over_direct_link() {
    let sandbox = SandboxEngine::start().await;
    let edge = Edge {
        sandbox: Arc::new(SandboxEngineHandle {
            local: sandbox.local.clone(),
            addr: sandbox.addr.clone(),
            device_id: sandbox.core.device_id.clone(),
        }),
        scopes: vec!["observe", "terminal"], // the edge's SANDBOX_SCOPES
        view: Arc::default(),
        pairings: Arc::default(),
    };
    let repo = repo();
    std::fs::write(repo.path().join("new.txt"), "not committed yet\n").unwrap();
    let (data, manager) = host(&edge, repo.path());

    let first = run(&manager, "cat new.txt; echo built > out.txt")
        .await
        .unwrap();
    assert_eq!(first.exit_code, Some(0), "{first:?}");
    assert!(
        first.output.contains("not committed yet"),
        "{}",
        first.output
    );
    assert_eq!(first.patch, PatchOutcome::Applied);
    assert_eq!(
        std::fs::read_to_string(repo.path().join("out.txt")).unwrap(),
        "built\n"
    );
    assert_eq!(*edge.pairings.lock().unwrap(), 1);

    // A second run resumes the pairing; a new manager on the same data
    // folder (an engine restart) resumes it too, without a new offer.
    run(&manager, "true").await.unwrap();
    drop(manager);
    let restarted = CloudSandboxes::with_timing(
        data.path(),
        "host-dev",
        Arc::new(OneSession {
            cwd: repo.path().to_path_buf(),
            rows: Mutex::default(),
        }),
        Arc::new(Source(edge.clone())),
        Arc::new(DirectLinks::new(
            data.path().to_path_buf(),
            CloudSandboxes::links_file(data.path()),
            "host-dev".into(),
        )),
        Timing::default(),
    );
    let again = run(&restarted, "cat out.txt").await.unwrap();
    assert!(again.output.contains("built"));
    assert!(
        again
            .steps
            .contains(&"The sandbox already had these files".to_string()),
        "{:?}",
        again.steps
    );
    assert_eq!(
        *edge.pairings.lock().unwrap(),
        1,
        "resumed, not paired again"
    );
}

#[tokio::test]
async fn a_pairing_without_terminal_cant_run_anything() {
    let sandbox = SandboxEngine::start().await;
    let edge = Edge {
        sandbox: Arc::new(SandboxEngineHandle {
            local: sandbox.local.clone(),
            addr: sandbox.addr.clone(),
            device_id: sandbox.core.device_id.clone(),
        }),
        scopes: vec!["observe"],
        view: Arc::default(),
        pairings: Arc::default(),
    };
    let repo = repo();
    let (_data, manager) = host(&edge, repo.path());
    let error = run(&manager, "true").await.unwrap_err();
    assert!(error.contains("terminal"), "{error}");
}
