//! Cloud runner mode (docs/design/cloud-device.md) against a stub edge + stub
//! GitHub on plain tokio TcpListeners: enrollment, signed runner tokens, the
//! fork/template identity guard, heartbeats, and the credential broker.

#![cfg(unix)]

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use halterio_engine::credentials::{BrokerConfig, CredentialBroker, GITHUB_NOT_CONNECTED};
use halterio_engine::runner::{self, RunnerIdentity};
use halterio_engine::{Auth, AuthConfig, AuthState, Engine};
use halterio_proto::{HarnessId, RunRequest};
use halterio_rpc::{TokenError, TokenSource};

// ---------------------------------------------------------------------------
// Stub HTTP server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Req {
    method: String,
    /// Path including the query string.
    path: String,
    bearer: Option<String>,
    body: Value,
}

type Handler = Box<dyn FnMut(&Req) -> (u16, Value) + Send>;

struct Stub {
    port: u16,
    requests: Arc<Mutex<Vec<Req>>>,
    handler: Arc<Mutex<Handler>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Stub {
    async fn start(handler: impl FnMut(&Req) -> (u16, Value) + Send + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler: Arc<Mutex<Handler>> = Arc::new(Mutex::new(Box::new(handler)));
        let (reqs, h) = (requests.clone(), handler.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let (reqs, h) = (reqs.clone(), h.clone());
                tokio::spawn(async move {
                    let Some(req) = read_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let (status, body) = (h.lock().unwrap())(&req);
                    let body = body.to_string();
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Stub {
            port,
            requests,
            handler,
            task,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn set(&self, handler: impl FnMut(&Req) -> (u16, Value) + Send + 'static) {
        *self.handler.lock().unwrap() = Box::new(handler);
    }

    fn requests(&self, path_prefix: &str) -> Vec<Req> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.starts_with(path_prefix))
            .cloned()
            .collect()
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<Req> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let mut length = 0usize;
    let mut bearer = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "authorization" => bearer = value.trim().strip_prefix("Bearer ").map(str::to_string),
            _ => {}
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Req {
        method,
        path,
        bearer,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

// ---------------------------------------------------------------------------
// Edge behavior
// ---------------------------------------------------------------------------

const ORG: &str = "org_1";
const USER: &str = "user_1";

fn b64url(bytes: &[u8]) -> String {
    B64URL.encode(bytes)
}

fn jwt(ttl_secs: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let claims = json!({"sub": USER, "org_id": ORG, "dev": "cloud-a", "kind": "runner",
        "iat": now, "exp": now + ttl_secs});
    format!(
        "{}.{}.sig",
        b64url(br#"{"alg":"ES256"}"#),
        b64url(claims.to_string().as_bytes())
    )
}

fn verify(public_key: &str, message: &str, sig: &str) -> bool {
    let key = ring::signature::UnparsedPublicKey::new(
        &ring::signature::ED25519,
        B64URL.decode(public_key).unwrap(),
    );
    key.verify(message.as_bytes(), &B64URL.decode(sig).unwrap())
        .is_ok()
}

/// A stateful fake edge: enrollment stores the public key; tokens and grants
/// must be signed by it with strictly increasing `ts` (one fence per route).
#[derive(Default)]
struct Edge {
    public_keys: HashMap<String, String>,
    last_token_ts: i64,
    last_grant_ts: i64,
    enroll_status: Vec<u16>,
    token_ttl: i64,
    token_reject: bool,
    /// provider → (status, body). Absent → 403 not_authorized.
    grants: HashMap<String, (u16, Value)>,
    stale_once: bool,
    /// Every `github` grant request's `repo`.
    github_repos: Vec<String>,
    /// Grant requests seen, per provider.
    grant_requests: HashMap<String, usize>,
}

fn edge_handler(state: Arc<Mutex<Edge>>) -> impl FnMut(&Req) -> (u16, Value) + Send + 'static {
    move |req: &Req| {
        let mut edge = state.lock().unwrap();
        let path = req.path.as_str();
        let b = &req.body;
        match (req.method.as_str(), path) {
            ("POST", "/runner/enroll") => {
                let status = if edge.enroll_status.is_empty() {
                    200
                } else {
                    edge.enroll_status.remove(0)
                };
                if status != 200 {
                    return (status, json!({"error": "bad_code", "message": "code used"}));
                }
                edge.public_keys.insert(
                    b["deviceId"].as_str().unwrap().into(),
                    b["publicKey"].as_str().unwrap().into(),
                );
                (200, json!({"ok": true}))
            }
            ("POST", "/runner/token") => {
                if edge.token_reject {
                    return (
                        403,
                        json!({"error": "forbidden", "message": "device deleted"}),
                    );
                }
                let device = b["deviceId"].as_str().unwrap();
                let ts = b["ts"].as_i64().unwrap();
                let message = format!(
                    "halterio-runner-token\n{}\n{}\n{device}\n{ts}",
                    b["orgId"].as_str().unwrap(),
                    b["userId"].as_str().unwrap()
                );
                let Some(key) = edge.public_keys.get(device).cloned() else {
                    return (403, json!({"error": "device_unknown"}));
                };
                if !verify(&key, &message, b["sig"].as_str().unwrap()) {
                    return (401, json!({"error": "bad_signature"}));
                }
                if ts <= edge.last_token_ts {
                    return (401, json!({"error": "stale"}));
                }
                edge.last_token_ts = ts;
                let ttl = if edge.token_ttl == 0 {
                    3600
                } else {
                    edge.token_ttl
                };
                (
                    200,
                    json!({"accessToken": jwt(ttl), "expiresAt": chrono::Utc::now().timestamp_millis() + ttl * 1000}),
                )
            }
            ("POST", "/runner/heartbeat") => {
                if req.bearer.is_none() {
                    return (401, json!({"error": "unauthorized"}));
                }
                (200, json!({"ok": true}))
            }
            ("POST", p) if p == format!("/vault/{ORG}/grant") => {
                if req.bearer.is_none() {
                    return (401, json!({"error": "unauthorized"}));
                }
                let device = b["deviceId"].as_str().unwrap();
                let provider = b["provider"].as_str().unwrap();
                let ts = b["ts"].as_i64().unwrap();
                let message = format!("halterio-vault-grant\n{USER}\n{device}\n{provider}\n{ts}");
                let key = edge.public_keys.get(device).cloned().unwrap_or_default();
                if !verify(&key, &message, b["sig"].as_str().unwrap()) {
                    return (401, json!({"error": "bad_signature"}));
                }
                if edge.stale_once {
                    edge.stale_once = false;
                    return (401, json!({"error": "stale", "message": "replayed"}));
                }
                if ts <= edge.last_grant_ts {
                    return (401, json!({"error": "stale"}));
                }
                edge.last_grant_ts = ts;
                *edge.grant_requests.entry(provider.into()).or_default() += 1;
                // Like the vault: a GitHub grant must name its repository.
                if provider == "github" {
                    let Some(repo) = b["repo"].as_str() else {
                        return (
                            400,
                            json!({"error": "bad_request", "message": "repo required"}),
                        );
                    };
                    edge.github_repos.push(repo.into());
                }
                edge.grants.get(provider).cloned().unwrap_or((
                    403,
                    json!({"error": "not_authorized", "message": "not connected"}),
                ))
            }
            _ => (404, json!({"error": "not_found"})),
        }
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    data_dir: std::path::PathBuf,
    home: std::path::PathBuf,
    edge: Stub,
    state: Arc<Mutex<Edge>>,
}

impl Rig {
    async fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let state = Arc::new(Mutex::new(Edge::default()));
        let edge = Stub::start(edge_handler(state.clone())).await;
        Rig {
            _dir: dir,
            data_dir,
            home,
            edge,
            state,
        }
    }

    fn broker_config(&self, github_api: &str) -> BrokerConfig {
        BrokerConfig {
            mode: halterio_engine::credentials::BrokerMode::Runner,
            data_dir: self.data_dir.clone(),
            home: self.home.clone(),
            github_api: github_api.into(),
            claude_config_dir: self.home.join(".claude"),
            claude_config_file: self.home.join(".claude.json"),
            claude_env_login: false,
            codex_env_login: false,
            gh_config_dir: self.home.join(".config/gh"),
            gh_env_login: false,
            github_repo: Some("acme/app".into()),
        }
    }

    async fn bootstrap(&self, enroll: Option<&str>) -> Result<Option<RunnerIdentity>, String> {
        runner::bootstrap_with(
            &self.data_dir,
            &self.edge.url(),
            enroll,
            &reqwest::Client::new(),
            &self.broker_config("http://127.0.0.1:9"),
        )
        .await
        .map_err(|e| e.to_string())
    }

    async fn enrolled(&self) -> Arc<RunnerIdentity> {
        Arc::new(
            self.bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.secret-code")))
                .await
                .unwrap()
                .unwrap(),
        )
    }

    fn auth(&self, identity: Arc<RunnerIdentity>) -> Auth {
        Auth::new_runner(
            AuthConfig::new(identity.edge_url(), &self.data_dir),
            identity,
        )
    }

    fn grant(&self, provider: &str, status: u16, body: Value) {
        self.state
            .lock()
            .unwrap()
            .grants
            .insert(provider.into(), (status, body));
    }

    fn broker(&self, identity: Arc<RunnerIdentity>, github_api: &str) -> CredentialBroker {
        let auth = self.auth(identity.clone());
        CredentialBroker::new(self.broker_config(github_api), identity, Arc::new(auth))
    }
}

fn in_ms(secs: i64) -> i64 {
    chrono::Utc::now().timestamp_millis() + secs * 1000
}

fn run_request() -> RunRequest {
    serde_json::from_str(
        r#"{"prompt":"p","model":null,"reasoning":null,"cwd":".","sandbox":"workspace-write","resume":null}"#,
    )
    .unwrap()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

// ---------------------------------------------------------------------------
// Enrollment + identity
// ---------------------------------------------------------------------------

#[tokio::test]
async fn enrollment_retries_network_failures_then_persists_identity() {
    let rig = Rig::new().await;
    rig.state.lock().unwrap().enroll_status = vec![503];
    let identity = rig.enrolled().await;

    let enrolls = rig.edge.requests("/runner/enroll");
    assert_eq!(enrolls.len(), 2, "one 503, then success");
    let body = &enrolls[1].body;
    assert_eq!(body["orgId"], ORG);
    assert_eq!(body["userId"], USER);
    assert_eq!(body["deviceId"], "cloud-a");
    assert_eq!(body["code"], "secret-code");
    assert_eq!(body["publicKey"], identity.public_key());
    assert_eq!(B64URL.decode(identity.public_key()).unwrap().len(), 32);

    let runner_json: Value =
        serde_json::from_slice(&std::fs::read(rig.data_dir.join("runner.json")).unwrap()).unwrap();
    assert_eq!(
        runner_json,
        json!({"orgId": ORG, "userId": USER, "deviceId": "cloud-a", "edgeUrl": rig.edge.url()})
    );
    assert_eq!(mode(&rig.data_dir.join("runner.json")), 0o600);
    assert_eq!(mode(&rig.data_dir.join("runner-key")), 0o600);
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("device-id")).unwrap(),
        "cloud-a"
    );
}

#[tokio::test]
async fn a_rejected_enrollment_code_is_fatal() {
    let rig = Rig::new().await;
    rig.state.lock().unwrap().enroll_status = vec![400];
    let err = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.used-code")))
        .await
        .unwrap_err();
    assert!(err.contains("rejected"), "{err}");
    assert!(!rig.data_dir.join("runner.json").exists());
    assert_eq!(
        rig.edge.requests("/runner/enroll").len(),
        1,
        "no retry on 4xx"
    );
}

#[tokio::test]
async fn no_runner_json_and_no_env_is_not_a_runner() {
    let rig = Rig::new().await;
    assert!(rig.bootstrap(None).await.unwrap().is_none());
}

#[tokio::test]
async fn runner_json_wins_when_the_env_names_the_same_device() {
    let rig = Rig::new().await;
    let first = rig.enrolled().await;
    // Restart with the provisioning env still set (same device): no re-enroll.
    let again = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-a.secret-code")))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rig.edge.requests("/runner/enroll").len(), 1);
    assert_eq!(again.public_key(), first.public_key());
    assert_eq!(again.device_id(), "cloud-a");
    // And without the env at all.
    let plain = rig.bootstrap(None).await.unwrap().unwrap();
    assert_eq!(plain.public_key(), first.public_key());
}

#[tokio::test]
async fn copied_identity_with_a_new_enroll_code_reenrolls_as_the_new_device() {
    let rig = Rig::new().await;
    let old = rig.enrolled().await;
    // The forked disk also carries the old device's managed credentials.
    let codex_home = rig.data_dir.join("cloud/codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), r#"{"tokens":{}}"#).unwrap();
    std::fs::write(
        rig.data_dir.join("cloud/git-credentials"),
        "https://x-access-token:old@github.com\n",
    )
    .unwrap();
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "old-at", "refreshToken": "", "expiresAt": 1},
               "mcpOAuth": {"server": "keep"}})
        .to_string(),
    )
    .unwrap();
    let repo = rig.data_dir.join("repos/app/README.md");
    std::fs::create_dir_all(repo.parent().unwrap()).unwrap();
    std::fs::write(&repo, "user file").unwrap();

    let new = rig
        .bootstrap(Some(&format!("{ORG}.{USER}.cloud-b.fresh-code")))
        .await
        .unwrap()
        .unwrap();

    let enrolls = rig.edge.requests("/runner/enroll");
    assert_eq!(enrolls.len(), 2);
    assert_eq!(enrolls[1].body["deviceId"], "cloud-b");
    assert_ne!(
        new.public_key(),
        old.public_key(),
        "a NEW key per enrollment"
    );
    assert_eq!(new.device_id(), "cloud-b");
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("device-id")).unwrap(),
        "cloud-b"
    );
    let runner_json: Value =
        serde_json::from_slice(&std::fs::read(rig.data_dir.join("runner.json")).unwrap()).unwrap();
    assert_eq!(runner_json["deviceId"], "cloud-b");
    assert!(!codex_home.exists(), "managed CODEX_HOME discarded");
    assert!(!rig.data_dir.join("cloud/git-credentials").exists());
    let claude: Value =
        serde_json::from_slice(&std::fs::read(rig.home.join(".claude/.credentials.json")).unwrap())
            .unwrap();
    assert!(
        claude.get("claudeAiOauth").is_none(),
        "managed Claude login dropped"
    );
    assert_eq!(claude["mcpOAuth"]["server"], "keep");
    assert_eq!(std::fs::read_to_string(&repo).unwrap(), "user file");
}

#[tokio::test]
async fn discarding_a_copied_identity_keeps_a_native_claude_login() {
    let rig = Rig::new().await;
    rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    let native = json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt-native", "expiresAt": 1}});
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        native.to_string(),
    )
    .unwrap();
    rig.bootstrap(Some(&format!("{ORG}.{USER}.cloud-b.fresh-code")))
        .await
        .unwrap()
        .unwrap();
    let after: Value =
        serde_json::from_slice(&std::fs::read(rig.home.join(".claude/.credentials.json")).unwrap())
            .unwrap();
    assert_eq!(after, native);
}

// ---------------------------------------------------------------------------
// Runner auth
// ---------------------------------------------------------------------------

#[tokio::test]
async fn runner_auth_is_signed_in_and_mints_signed_monotonic_tokens() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());

    match auth.state() {
        AuthState::SignedIn { user, org_id } => {
            assert_eq!(user.id, USER);
            assert_eq!(user.email, "");
            assert_eq!(org_id.as_deref(), Some(ORG));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(auth.user_id().as_deref(), Some(USER));
    assert!(auth.is_runner());
    assert!(!auth.workos_enabled());
    assert_eq!(
        Engine::initial_workspace_scope(&auth),
        halterio_proto::WorkspaceScope::Synced
    );
    // Sign-out is meaningless for a runner.
    auth.sign_out();
    assert!(auth.state().is_signed_in());
    assert!(!rig.data_dir.join("session.json").exists());

    // Single-flight: concurrent consumers share one signed request.
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let auth = auth.clone();
        tasks.spawn(async move { auth.access_token().await });
    }
    let mut tokens = Vec::new();
    while let Some(result) = tasks.join_next().await {
        tokens.push(result.unwrap().unwrap());
    }
    assert!(tokens.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(rig.edge.requests("/runner/token").len(), 1);
    // Cached while fresh; TokenSource agrees.
    assert_eq!(TokenSource::token(&auth).await.unwrap(), tokens[0]);
    assert_eq!(rig.edge.requests("/runner/token").len(), 1);

    // Short-lived tokens refresh on every use, each with a larger ts (the
    // stub's fence would answer `stale` otherwise).
    rig.state.lock().unwrap().token_ttl = 10;
    let fresh = rig.auth(identity.clone());
    for _ in 0..3 {
        fresh.access_token().await.unwrap();
    }
    let ts: Vec<i64> = rig
        .edge
        .requests("/runner/token")
        .iter()
        .map(|r| r.body["ts"].as_i64().unwrap())
        .collect();
    assert_eq!(ts.len(), 4);
    assert!(ts.windows(2).all(|w| w[1] > w[0]), "{ts:?}");
    for req in rig.edge.requests("/runner/token") {
        let b = &req.body;
        let message = format!(
            "halterio-runner-token\n{ORG}\n{USER}\ncloud-a\n{}",
            b["ts"].as_i64().unwrap()
        );
        assert!(verify(
            &identity.public_key(),
            &message,
            b["sig"].as_str().unwrap()
        ));
    }
}

#[tokio::test]
async fn a_rejected_runner_reads_signed_out_but_stays_up() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.state.lock().unwrap().token_reject = true;
    let auth = rig.auth(identity);
    assert!(matches!(
        auth.access_token().await,
        Err(TokenError::SignedOut)
    ));
    // The identity never changes; the engine is not torn down.
    assert!(auth.state().is_signed_in());
}

#[tokio::test]
async fn heartbeat_reports_active_runs_with_the_runner_bearer() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());
    // Relay traffic: what a person does there counts (opening a terminal,
    // typing in it, writing a file); looking does not (the dial readiness
    // probe, EngineReady, lists, watches) — an open sidebar must not keep a
    // machine from its idle sleep.
    struct Echo;
    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for Echo {
        async fn handle(
            &self,
            _method: &str,
            params: Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            halterio_rpc::RpcReply::value(&params)
        }
    }
    let activity = runner::RelayActivity::default();
    let served = activity.wrap(Arc::new(Echo));
    use halterio_rpc::methods;
    for (method, params) in [
        (methods::LIST_HARNESSES, json!({ "readinessProbe": true })),
        (methods::ENGINE_READY, json!({})),
        (methods::LIST_HARNESSES, json!({})),
        (methods::LIST_REPOS, json!({})),
        (methods::WATCH_QUEUE, json!({"chatId": "c"})),
        (methods::OPEN_TERMINAL, json!({})),
        (methods::WRITE_TERMINAL, json!({})),
        (methods::WRITE_WORKSPACE_FILE, json!({})),
    ] {
        served.handle(method, params).await.unwrap();
    }
    let task = runner::spawn_heartbeat(
        identity.edge_url(),
        Arc::new(auth),
        Arc::new(|| 2),
        activity.clone(),
        Duration::from_millis(50),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while rig.edge.requests("/runner/heartbeat").len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("heartbeats");
    task.abort();
    let beats = rig.edge.requests("/runner/heartbeat");
    assert_eq!(beats[0].body, json!({"activeRuns": 2, "clients": 3}));
    // Drained by the delivered beat: an idle open link reports nothing.
    assert_eq!(beats[1].body, json!({"activeRuns": 2, "clients": 0}));
    assert!(beats[0].bearer.as_deref().is_some_and(|b| b.contains('.')));
}

// ---------------------------------------------------------------------------
// Credential broker
// ---------------------------------------------------------------------------

#[tokio::test]
async fn openai_key_becomes_a_managed_codex_home() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/config.toml"), "model = \"gpt-6\"\n").unwrap();
    rig.grant(
        "openai-key",
        200,
        json!({"provider": "openai-key", "accessToken": "sk-own", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();

    let home = rig.data_dir.join("cloud/codex-home");
    assert_eq!(
        request.env.get("CODEX_HOME").map(String::as_str),
        Some(home.to_str().unwrap())
    );
    assert!(
        !request.env.contains_key("GH_TOKEN"),
        "github not connected"
    );
    let auth: Value =
        serde_json::from_slice(&std::fs::read(home.join("auth.json")).unwrap()).unwrap();
    assert_eq!(auth, json!({"OPENAI_API_KEY": "sk-own"}));
    assert_eq!(mode(&home.join("auth.json")), 0o600);
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    assert!(config.contains("cli_auth_credentials_store = \"file\""));
    assert!(config.contains("model = \"gpt-6\""));
    // The secret never serializes with the request.
    assert!(!serde_json::to_string(&request).unwrap().contains("sk-own"));
}
#[tokio::test]
async fn revoking_the_openai_key_removes_it_and_a_machine_login_takes_over() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "openai-key",
        200,
        json!({"provider": "openai-key", "accessToken": "sk-own", "expiresAt": in_ms(86_400 * 365), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();
    let auth_file = rig.data_dir.join("cloud/codex-home/auth.json");
    let auth: Value = serde_json::from_slice(&std::fs::read(&auth_file).unwrap()).unwrap();
    assert_eq!(auth, json!({"OPENAI_API_KEY": "sk-own"}));

    // Disconnected later (fresh broker: no cache): the stale file goes away,
    // and with no login of the sandbox's own the run is refused up front,
    // saying where to sign in.
    rig.state.lock().unwrap().grants.clear();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    assert_eq!(
        broker
            .prepare(HarnessId::Codex, &mut request)
            .await
            .unwrap_err(),
        halterio_engine::credentials::CODEX_NOT_SIGNED_IN
    );
    assert!(!request.env.contains_key("CODEX_HOME"));
    assert!(!auth_file.exists());
    // A sandbox `codex login` is used as is.
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/auth.json"), "{}").unwrap();
    let mut request = run_request();
    broker
        .prepare(HarnessId::Codex, &mut request)
        .await
        .unwrap();
    assert!(!request.env.contains_key("CODEX_HOME"));
}

/// SI3: the broker never asks the vault for a subscription login, even from a
/// vault that would still answer one.
#[tokio::test]
async fn a_broker_never_asks_the_vault_for_a_subscription_login() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "claude",
        200,
        json!({"provider": "claude", "accessToken": "sk-ant-oat-x", "expiresAt": in_ms(4 * 3600), "generation": 2}),
    );
    rig.grant(
        "codex",
        200,
        json!({"provider": "codex", "accessToken": "chatgpt-at", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut claude = run_request();
    assert_eq!(
        broker
            .prepare(HarnessId::ClaudeCode, &mut claude)
            .await
            .unwrap_err(),
        halterio_engine::credentials::CLAUDE_NOT_SIGNED_IN
    );
    let mut codex = run_request();
    assert_eq!(
        broker
            .prepare(HarnessId::Codex, &mut codex)
            .await
            .unwrap_err(),
        halterio_engine::credentials::CODEX_NOT_SIGNED_IN
    );
    broker.refresh_due().await;
    let asked = rig.state.lock().unwrap().grant_requests.clone();
    assert!(!asked.contains_key("claude") && !asked.contains_key("codex"), "{asked:?}");
    assert!(!rig.home.join(".claude/.credentials.json").exists());
    assert!(!rig.data_dir.join("cloud/codex-home/auth.json").exists());
    assert!(claude.env.is_empty() && codex.env.is_empty());
}

/// SI3: a machine an older broker served keeps no subscription login of the
/// vault's: making a broker deletes them and puts back the native Claude
/// login one had displaced.
#[tokio::test]
async fn starting_a_broker_deletes_the_subscription_logins_an_older_one_wrote() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let codex_auth = rig.data_dir.join("cloud/codex-home/auth.json");
    std::fs::create_dir_all(codex_auth.parent().unwrap()).unwrap();
    std::fs::write(
        &codex_auth,
        json!({"OPENAI_API_KEY": null, "tokens": {"id_token": "i", "access_token": "chatgpt-at",
               "refresh_token": "", "account_id": "a"}, "last_refresh": "2026-11-01T00:00:00Z"})
        .to_string(),
    )
    .unwrap();
    let creds = rig.home.join(".claude/.credentials.json");
    std::fs::create_dir_all(creds.parent().unwrap()).unwrap();
    std::fs::write(
        &creds,
        json!({"claudeAiOauth": {"accessToken": "sk-ant-oat-vault", "refreshToken": "", "expiresAt": 1},
               "mcpOAuth": {"srv": {}}})
        .to_string(),
    )
    .unwrap();
    let native = json!({"accessToken": "native-at", "refreshToken": "rt-native", "expiresAt": 5});
    let backup = rig.data_dir.join("cloud/claude-native-credentials.json");
    std::fs::write(&backup, native.to_string()).unwrap();

    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert!(!codex_auth.exists());
    assert!(!backup.exists());
    let after: Value = serde_json::from_slice(&std::fs::read(&creds).unwrap()).unwrap();
    assert_eq!(after["claudeAiOauth"], native);
    assert!(after.get("mcpOAuth").is_some(), "siblings kept");
    // The native login is what Claude Code runs on now.
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert!(request.env.is_empty(), "{:?}", request.env.keys());
}
#[tokio::test]
async fn native_claude_login_is_left_alone_then_api_key_is_the_fallback() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-api", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    let path = rig.home.join(".claude/.credentials.json");
    let native = json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt-native", "expiresAt": 1}});
    std::fs::write(&path, native.to_string()).unwrap();

    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert!(request.env.is_empty(), "{:?}", request.env.keys());
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(),
        native
    );

    std::fs::remove_file(&path).unwrap();
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-api")
    );
    assert!(!path.exists(), "no credential file is ever invented");
}

#[tokio::test]
async fn a_claude_plan_token_from_the_vault_runs_claude_code_on_the_plan() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-oat01-plan", "expiresAt": in_ms(3600),
               "generation": 1, "kind": "claude-plan", "plan": "max"}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request
            .env
            .get("CLAUDE_CODE_OAUTH_TOKEN")
            .map(String::as_str),
        Some("sk-ant-oat01-plan")
    );
    assert_eq!(
        request
            .env
            .get("CLAUDE_CODE_SUBSCRIPTION_TYPE")
            .map(String::as_str),
        Some("max")
    );
    assert!(
        !request.env.contains_key("ANTHROPIC_API_KEY"),
        "a plan token is never sent as an API key"
    );
}

#[tokio::test]
async fn github_grant_sets_env_git_store_helper_and_gh_hosts() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_token", "expiresAt": in_ms(8 * 3600),
               "account": "octo", "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    // No Claude login here, so the run itself is refused; GitHub is wired
    // regardless (terminals use it too).
    assert_eq!(
        broker
            .prepare(HarnessId::ClaudeCode, &mut request)
            .await
            .unwrap_err(),
        halterio_engine::credentials::CLAUDE_NOT_SIGNED_IN
    );
    // Never in the run's environment: fixed at spawn, it would outlive the
    // hour-long token (and `gh` prefers it over the refreshed hosts.yml).
    assert!(!request.env.contains_key("GH_TOKEN"));
    assert!(!request.env.contains_key("GITHUB_TOKEN"));
    let store = rig.data_dir.join("cloud/git-credentials");
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        "https://x-access-token:ghu_token@github.com\n"
    );
    assert_eq!(mode(&store), 0o600);
    let helper = std::process::Command::new("git")
        .args([
            "config",
            "--global",
            "--get-all",
            "credential.https://github.com.helper",
        ])
        .env("HOME", &rig.home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    // An empty helper first: it resets the list, so a system helper (Apple
    // git's osxkeychain) never also stores the App token.
    assert_eq!(
        String::from_utf8_lossy(&helper.stdout),
        format!("\nstore --file=\"{}\"\n", store.display())
    );
    let hosts = std::fs::read_to_string(rig.home.join(".config/gh/hosts.yml")).unwrap();
    assert!(hosts.contains("oauth_token: ghu_token"));
    assert!(hosts.contains("user: octo"));
}

/// Agents on Cloud commit as the signed-in GitHub user (author and
/// committer), never as the App whose token pushes: the identity rides the
/// run's environment, which outranks any git config an agent sets. The
/// machine's global identity follows for the user's own terminals.
#[tokio::test]
async fn runs_commit_as_the_signed_in_github_user() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600),
               "account": "octo", "generation": 1}),
    );
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let github = Stub::start(|req: &Req| {
        if req.path == "/users/octo" {
            (
                200,
                json!({"login": "octo", "id": 583231, "name": "Octo Cat"}),
            )
        } else {
            (404, json!({}))
        }
    })
    .await;
    let broker = rig.broker(identity, &github.url());
    let mut request = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    let email = "583231+octo@users.noreply.github.com";
    for (key, value) in [
        ("GIT_AUTHOR_NAME", "Octo Cat"),
        ("GIT_AUTHOR_EMAIL", email),
        ("GIT_COMMITTER_NAME", "Octo Cat"),
        ("GIT_COMMITTER_EMAIL", email),
    ] {
        assert_eq!(
            request.env.get(key).map(String::as_str),
            Some(value),
            "{key}"
        );
    }
    let global = |key: &str| {
        let out = std::process::Command::new("git")
            .args(["config", "--global", key])
            .env("HOME", &rig.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(global("user.email"), email);
    assert_eq!(global("user.name"), "Octo Cat");

    // Looked up once per login.
    let mut again = run_request();
    broker
        .prepare(HarnessId::ClaudeCode, &mut again)
        .await
        .unwrap();
    assert_eq!(
        again.env.get("GIT_AUTHOR_EMAIL").map(String::as_str),
        Some(email)
    );
    assert_eq!(github.requests("/users/").len(), 1);
}

#[tokio::test]
async fn grants_are_cached_fall_back_offline_and_drop_on_revocation() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    // 4 minutes left: inside the 5-minute slack, so every use re-asks.
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(240), "generation": 1}),
    );
    let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));

    // Vault unreachable (503): the cached, still-valid grant keeps working.
    rig.grant("anthropic-key", 503, json!({"error": "unavailable"}));
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));

    // Revoked (403): the cached grant is dropped immediately.
    rig.grant("anthropic-key", 403, json!({"error": "device_revoked"}));
    assert_eq!(broker.prepare_claude().await, None);

    // A long-lived grant is served from cache without asking again.
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k2", "expiresAt": in_ms(86_400), "generation": 2}),
    );
    // (Same identity: one process has one strictly increasing ts counter.)
    let broker2 = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(broker2.prepare_claude().await.as_deref(), Some("k2"));
    let asked = rig.edge.requests("/vault/").len();
    assert_eq!(broker2.prepare_claude().await.as_deref(), Some("k2"));
    // The key comes from cache: no new vault round trip.
    assert_eq!(rig.edge.requests("/vault/").len(), asked);
}

/// The credential a run would use, as the broker fingerprints it for
/// replacing a parked session: the login first, then the key; unknown while
/// the vault is down. (A fresh broker per step: no cached answers.)
#[tokio::test]
async fn the_run_credential_follows_the_active_account() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(86_400 * 365), "generation": 1}),
    );
    let fingerprint = |harness| {
        let broker = rig.broker(identity.clone(), "http://127.0.0.1:9");
        async move { broker.credential(harness).await }
    };
    assert_eq!(
        fingerprint(HarnessId::ClaudeCode).await.as_deref(),
        Some("anthropic-key:1")
    );
    // Another key became the active account.
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k2", "expiresAt": in_ms(86_400 * 365), "generation": 4}),
    );
    assert_eq!(
        fingerprint(HarnessId::ClaudeCode).await.as_deref(),
        Some("anthropic-key:4")
    );
    rig.grant(
        "anthropic-key",
        404,
        json!({"error": "not_found", "message": "no anthropic-key credential"}),
    );
    assert_eq!(
        fingerprint(HarnessId::ClaudeCode).await.as_deref(),
        Some("none")
    );
    rig.grant("anthropic-key", 503, json!({"error": "unavailable"}));
    assert_eq!(
        fingerprint(HarnessId::ClaudeCode).await,
        None,
        "unknown is not a change"
    );
    // The machine's own Claude login comes first, whatever the vault says.
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 1}}).to_string(),
    )
    .unwrap();
    assert_eq!(
        fingerprint(HarnessId::ClaudeCode).await.as_deref(),
        Some("native")
    );
    // Codex: the key, else the machine's own login.
    rig.grant(
        "openai-key",
        200,
        json!({"provider": "openai-key", "accessToken": "sk", "expiresAt": in_ms(86_400), "generation": 2}),
    );
    assert_eq!(
        fingerprint(HarnessId::Codex).await.as_deref(),
        Some("openai-key:2")
    );
    rig.grant("openai-key", 404, json!({"error": "not_found"}));
    assert_eq!(fingerprint(HarnessId::Codex).await.as_deref(), Some("none"));
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/auth.json"), "{}").unwrap();
    assert_eq!(fingerprint(HarnessId::Codex).await.as_deref(), Some("native"));
    assert_eq!(fingerprint(HarnessId::Cursor).await, None);
}
#[tokio::test]
async fn a_stale_grant_timestamp_is_retried_once_with_a_larger_ts() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "k1", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    rig.state.lock().unwrap().stale_once = true;
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(broker.prepare_claude().await.as_deref(), Some("k1"));
    let ts: Vec<i64> = rig
        .edge
        .requests("/vault/")
        .iter()
        .map(|r| r.body["ts"].as_i64().unwrap())
        .collect();
    assert!(ts.windows(2).all(|w| w[1] > w[0]), "{ts:?}");
}

// ---------------------------------------------------------------------------
// ListGithubRepos
// ---------------------------------------------------------------------------

fn gh_repo(name: &str, pushed: &str) -> Value {
    json!({"full_name": name, "clone_url": format!("https://github.com/{name}.git"),
           "default_branch": "main", "private": true, "description": "d", "pushed_at": pushed})
}

#[tokio::test]
async fn github_repos_are_the_installation_tokens_repositories_filtered_and_sorted() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let github = Stub::start(|req: &Req| {
        assert_eq!(req.bearer.as_deref(), Some("ghs_installation"));
        let path = req.path.as_str();
        if path.starts_with("/installation/repositories?per_page=100&page=1") {
            let mut page: Vec<Value> = (0..100)
                .map(|i| gh_repo(&format!("acme/r{i:03}"), "2026-08-01T00:00:00Z"))
                .collect();
            page[0] = gh_repo("acme/api", "2026-09-01T00:00:00Z");
            (200, json!({"total_count": 102, "repositories": page}))
        } else if path.starts_with("/installation/repositories?per_page=100&page=2") {
            (
                200,
                json!({"total_count": 102, "repositories": [gh_repo("acme/web", "2026-09-20T00:00:00Z"),
                                                            gh_repo("acme/dots", "2026-09-10T00:00:00Z")]}),
            )
        } else {
            (404, json!({}))
        }
    })
    .await;
    let broker = rig.broker(identity, &github.url());
    let repos = broker.list_github_repos(None).await.unwrap();
    assert_eq!(repos.len(), 102);
    assert_eq!(
        repos[..3]
            .iter()
            .map(|r| r.full_name.as_str())
            .collect::<Vec<_>>(),
        ["acme/web", "acme/dots", "acme/api"]
    );
    assert!(repos[0].private);
    let filtered = broker.list_github_repos(Some("WEB")).await.unwrap();
    assert_eq!(
        filtered
            .iter()
            .map(|r| r.full_name.as_str())
            .collect::<Vec<_>>(),
        ["acme/web"]
    );
    // The grant named the session repository.
    assert_eq!(rig.state.lock().unwrap().github_repos, ["acme/app"]);
}

#[tokio::test]
async fn a_device_without_a_github_repository_never_asks_for_a_github_grant() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_installation", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let auth = rig.auth(identity.clone());
    let config = BrokerConfig {
        github_repo: None,
        ..rig.broker_config("http://127.0.0.1:9")
    };
    let broker = CredentialBroker::new(config, identity, Arc::new(auth));
    assert_eq!(broker.github_token().await, None);
    assert_eq!(
        broker.list_github_repos(None).await.unwrap_err(),
        GITHUB_NOT_CONNECTED
    );
    assert_eq!(rig.state.lock().unwrap().grant_requests.get("github"), None);
}

#[tokio::test]
async fn github_repos_without_a_grant_explain_how_to_connect() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    assert_eq!(
        broker.list_github_repos(None).await.unwrap_err(),
        GITHUB_NOT_CONNECTED
    );
}

#[tokio::test]
async fn list_github_repos_on_a_local_engine_asks_for_a_signed_in_account() {
    let dir = tempfile::tempdir().unwrap();
    let core = halterio_engine::EngineCore::assemble(
        dir.path(),
        Arc::new(halterio_engine::default_registry()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    let err = halterio_rpc::RpcService::handle(
        rpc.as_ref(),
        halterio_rpc::methods::LIST_GITHUB_REPOS,
        json!({"query": "x"}),
    )
    .await
    .err()
    .expect("a local-only engine can't reach the vault");
    // Laptops list through the edge's vault (they hold no GitHub grant); a
    // local profile has no edge, so it answers with the sign-in hint and
    // never pretends GitHub is merely disconnected.
    assert!(err.to_string().contains("signed-in Halterio account"), "{err}");
    assert!(!err.to_string().contains(GITHUB_NOT_CONNECTED), "{err}");
    core.shutdown().await;
}

// ---------------------------------------------------------------------------
// Background refresh + native-login safety
// ---------------------------------------------------------------------------

#[tokio::test]
async fn background_refresh_rewrites_github_credentials_before_expiry() {
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    // 8 minutes left: valid for a spawn (5-min slack), due for the refresher
    // (10-min lead).
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_v1", "expiresAt": in_ms(480), "generation": 1}),
    );
    let broker = rig.broker(identity, "http://127.0.0.1:9");
    let mut request = run_request();
    // No Claude login anywhere: refused, but GitHub is primed on the way.
    assert!(
        broker
            .prepare(HarnessId::ClaudeCode, &mut request)
            .await
            .is_err()
    );
    let store = rig.data_dir.join("cloud/git-credentials");
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        "https://x-access-token:ghu_v1@github.com\n"
    );
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghu_v2", "expiresAt": in_ms(8 * 3600), "generation": 2}),
    );
    broker.refresh_due().await;
    assert_eq!(
        std::fs::read_to_string(&store).unwrap(),
        "https://x-access-token:ghu_v2@github.com\n"
    );
    let asked = rig.state.lock().unwrap().grant_requests.clone();
    assert!(!asked.contains_key("claude") && !asked.contains_key("codex"), "{asked:?}");
}

// ---------------------------------------------------------------------------
// Cloud computer: a vault identity for API keys only
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_cloud_computer_enrolls_for_api_keys_and_keeps_its_own_device_id() {
    use halterio_engine::computer_vault::{self, EnrollParams};
    let rig = Rig::new().await;
    std::fs::write(rig.data_dir.join("device-id"), "dev-own").unwrap();
    let registry = halterio_engine::registry::HarnessRegistry::new();
    let params = || EnrollParams {
        enroll: format!("{ORG}.{USER}.cloud-v.code-1"),
        edge_url: rig.edge.url(),
    };
    let device = computer_vault::enroll(&registry, &rig.data_dir, params())
        .await
        .unwrap();
    assert_eq!(device, "cloud-v");
    // Its engine stays the device it paired as.
    assert_eq!(
        std::fs::read_to_string(rig.data_dir.join("device-id")).unwrap(),
        "dev-own"
    );
    assert!(!rig.data_dir.join(runner::RUNNER_FILE).exists());
    assert_eq!(
        mode(&rig.data_dir.join(computer_vault::VAULT_KEY_FILE)),
        0o600
    );
    let identity = computer_vault::load(&rig.data_dir).unwrap();
    assert_eq!(identity.device_id(), "cloud-v");
    // The same enrollment again (the edge's workflow retrying) is a no-op.
    computer_vault::enroll(&registry, &rig.data_dir, params())
        .await
        .unwrap();
    assert_eq!(rig.edge.requests("/runner/enroll").len(), 1);
    // A spent or wrong code is final, after one try.
    rig.state.lock().unwrap().enroll_status = vec![409];
    let refused = computer_vault::enroll(
        &registry,
        &rig.data_dir,
        EnrollParams {
            enroll: format!("{ORG}.{USER}.cloud-w.code-2"),
            edge_url: rig.edge.url(),
        },
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("409"), "{refused}");
    assert_eq!(rig.edge.requests("/runner/enroll").len(), 2);

    // Never on a runner, whose enrollment is its whole identity.
    let runner_rig = Rig::new().await;
    runner_rig.enrolled().await;
    let refused = computer_vault::enroll(
        &registry,
        &runner_rig.data_dir,
        EnrollParams {
            enroll: format!("{ORG}.{USER}.cloud-v.code-1"),
            edge_url: runner_rig.edge.url(),
        },
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("runner"), "{refused}");
}

/// What a provider put in the login shell (docs/design/cloud-providers.md
/// §3): after a sign-in on the machine, before the vault's.
#[cfg(unix)]
#[tokio::test]
async fn a_cloud_computer_uses_the_claude_sign_in_from_its_provider() {
    use halterio_engine::credentials::BrokerMode;
    use halterio_engine::registry::RunEnvironment;
    let rig = Rig::new().await;
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-api", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    std::fs::write(
        rig.home.join(".bash_profile"),
        "export CLAUDE_CODE_OAUTH_TOKEN=sk-ant-oat01-provider\n",
    )
    .unwrap();
    let identity = rig.enrolled().await;
    let broker = |mode| {
        CredentialBroker::new(
            BrokerConfig {
                mode,
                github_repo: None,
                ..rig.broker_config("http://127.0.0.1:9")
            },
            identity.clone(),
            Arc::new(rig.auth(identity.clone())),
        )
    };
    let computer = broker(BrokerMode::Computer);
    let env = |broker: CredentialBroker| {
        let mut request = run_request();
        request.cwd = rig.home.to_string_lossy().into_owned();
        async move {
            broker
                .prepare(HarnessId::ClaudeCode, &mut request)
                .await
                .unwrap();
            request.env
        }
    };
    let given = env(computer.clone()).await;
    assert_eq!(
        given.get("CLAUDE_CODE_OAUTH_TOKEN").map(String::as_str),
        Some("sk-ant-oat01-provider")
    );
    assert!(!given.contains_key("ANTHROPIC_API_KEY"));
    let credential = computer.credential(HarnessId::ClaudeCode).await.unwrap();
    assert!(credential.starts_with("shell:") && !credential.contains("sk-ant"));
    // It is an account of the computer, so a Cloud chat may use it.
    let mut accounts = Vec::new();
    computer.add_accounts(&mut accounts, None).await;
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].active && !accounts[0].switchable);

    // Boat also writes it to the CLI's file, without a refresh token. That is
    // no sign-in made on the machine: the provider's stays the one in use.
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "sk-ant-oat01-provider", "refreshToken": null, "expiresAt": null, "scopes": ["user:inference"]}})
            .to_string(),
    )
    .unwrap();
    assert_eq!(env(computer.clone()).await, given);
    let mut accounts = Vec::new();
    computer.add_accounts(&mut accounts, None).await;
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].active);

    // A session machine never asks its shell.
    let given = env(broker(BrokerMode::Runner)).await;
    assert_eq!(
        given.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-api")
    );

    // Signed in on the machine: that one, and the provider's is a spare row.
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 1}})
            .to_string(),
    )
    .unwrap();
    assert!(env(computer.clone()).await.is_empty());
    assert_eq!(
        computer.credential(HarnessId::ClaudeCode).await.as_deref(),
        Some("native")
    );
    let mut own = accounts.clone();
    own[0].id = "claude-own".into();
    computer.add_accounts(&mut own, None).await;
    assert_eq!(own.len(), 2);
    assert!(own[0].active && !own[1].active);

    // The account in use is signed out: runs take the provider's, and only
    // that row says so.
    let signed_out = rig.home.join("signed-out");
    let mut own = accounts.clone();
    own[0].id = "claude-own".into();
    computer.add_accounts(&mut own, Some(&signed_out)).await;
    assert!(!own[0].active && own[1].active);
    assert!(
        computer
            .credential_in(HarnessId::ClaudeCode, Some(&signed_out))
            .await
            .unwrap()
            .starts_with("shell:")
    );
}

#[tokio::test]
async fn a_cloud_computer_runs_on_its_own_login_then_the_vault_key() {
    use halterio_engine::credentials::{
        BrokerMode, COMPUTER_CLAUDE_NOT_SIGNED_IN, COMPUTER_CODEX_NOT_SIGNED_IN,
    };
    let rig = Rig::new().await;
    let identity = rig.enrolled().await;
    let auth = rig.auth(identity.clone());
    let broker = CredentialBroker::new(
        BrokerConfig {
            mode: BrokerMode::Computer,
            github_repo: None,
            ..rig.broker_config("http://127.0.0.1:9")
        },
        identity,
        Arc::new(auth),
    );
    let prepare = |harness, env: &[(&str, &Path)]| {
        let broker = broker.clone();
        let mut request = run_request();
        // Not a GitHub checkout (the test's own cwd is one).
        request.cwd = rig.home.to_string_lossy().into_owned();
        for (name, path) in env {
            request
                .env
                .insert((*name).into(), path.to_string_lossy().into_owned());
        }
        async move {
            let result = broker.prepare(harness, &mut request).await;
            result.map(|()| request.env)
        }
    };

    // Nothing anywhere: the run says where to add an account or a key.
    assert_eq!(
        prepare(HarnessId::ClaudeCode, &[]).await.unwrap_err(),
        COMPUTER_CLAUDE_NOT_SIGNED_IN
    );
    assert_eq!(
        prepare(HarnessId::Codex, &[]).await.unwrap_err(),
        COMPUTER_CODEX_NOT_SIGNED_IN
    );

    // The keys saved for Cloud fill in.
    rig.grant(
        "anthropic-key",
        200,
        json!({"provider": "anthropic-key", "accessToken": "sk-ant-api", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    rig.grant(
        "openai-key",
        200,
        json!({"provider": "openai-key", "accessToken": "sk-openai", "expiresAt": in_ms(86_400), "generation": 1}),
    );
    // Cached "not connected" answers last 30 s; a new broker asks again.
    let identity = rig.enrolled().await;
    let broker = CredentialBroker::new(
        BrokerConfig {
            mode: BrokerMode::Computer,
            github_repo: None,
            ..rig.broker_config("http://127.0.0.1:9")
        },
        identity.clone(),
        Arc::new(rig.auth(identity)),
    );
    let prepare = |harness, env: Vec<(&'static str, std::path::PathBuf)>| {
        let broker = broker.clone();
        let mut request = run_request();
        request.cwd = rig.home.to_string_lossy().into_owned();
        for (name, path) in env {
            request
                .env
                .insert(name.into(), path.to_string_lossy().into_owned());
        }
        async move {
            let result = broker.prepare(harness, &mut request).await;
            result.map(|()| request.env)
        }
    };
    let env = prepare(HarnessId::ClaudeCode, vec![]).await.unwrap();
    assert_eq!(
        env.get("ANTHROPIC_API_KEY").map(String::as_str),
        Some("sk-ant-api")
    );
    let env = prepare(HarnessId::Codex, vec![]).await.unwrap();
    let managed = halterio_engine::credentials::managed_codex_home(&rig.data_dir);
    assert_eq!(
        env.get("CODEX_HOME").map(String::as_str),
        Some(managed.to_string_lossy().as_ref())
    );

    // The machine's own logins win, in the account home the run uses.
    let claude_home = rig.home.join("accounts/claude-work");
    std::fs::create_dir_all(&claude_home).unwrap();
    std::fs::write(
        claude_home.join(".credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 1}})
            .to_string(),
    )
    .unwrap();
    let env = prepare(
        HarnessId::ClaudeCode,
        vec![("CLAUDE_CONFIG_DIR", claude_home.clone())],
    )
    .await
    .unwrap();
    assert!(!env.contains_key("ANTHROPIC_API_KEY"), "{:?}", env.keys());
    let codex_home = rig.home.join("accounts/codex-work");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(codex_home.join("auth.json"), "{}").unwrap();
    let env = prepare(HarnessId::Codex, vec![("CODEX_HOME", codex_home.clone())])
        .await
        .unwrap();
    assert_eq!(
        env.get("CODEX_HOME").map(String::as_str),
        Some(codex_home.to_string_lossy().as_ref()),
        "the run's own account home is kept"
    );
    // The default homes too.
    std::fs::create_dir_all(rig.home.join(".claude")).unwrap();
    std::fs::write(
        rig.home.join(".claude/.credentials.json"),
        json!({"claudeAiOauth": {"accessToken": "at", "refreshToken": "rt", "expiresAt": 1}})
            .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(rig.home.join(".codex")).unwrap();
    std::fs::write(rig.home.join(".codex/auth.json"), "{}").unwrap();
    assert!(
        prepare(HarnessId::ClaudeCode, vec![])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(prepare(HarnessId::Codex, vec![]).await.unwrap().is_empty());
    assert_eq!(
        broker.credential(HarnessId::Codex).await.as_deref(),
        Some("native")
    );
    // Outside a GitHub checkout a Cloud computer never asks for GitHub.
    assert_eq!(rig.state.lock().unwrap().grant_requests.get("github"), None);

    // A run in a clone of a GitHub repository (HC11): a token for that
    // repository only, one store line per repository, after the person's
    // own credential helper.
    rig.grant(
        "github",
        200,
        json!({"provider": "github", "accessToken": "ghs_app", "expiresAt": in_ms(3600), "generation": 1}),
    );
    let clone = rig.home.join("repos/app");
    std::fs::create_dir_all(&clone).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&clone)
            .env("HOME", &rig.home)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "https://github.com/acme/app.git"]);
    let mut request = run_request();
    request.cwd = clone.to_string_lossy().into_owned();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        rig.state
            .lock()
            .unwrap()
            .github_repos
            .last()
            .map(String::as_str),
        Some("acme/app")
    );
    let store =
        std::fs::read_to_string(halterio_engine::computer_github::store_path(&rig.data_dir))
            .unwrap();
    assert!(
        store.contains("x-access-token:ghs_app@github.com/acme/app.git"),
        "{store}"
    );
    assert!(
        !env_has_token(&request.env),
        "the token never rides the run's environment"
    );
    // `gh` gets the same token, in a config dir of the repository's own, so
    // the agent can open a pull request.
    let gh_dir = halterio_engine::computer_github::gh_config_dir(&rig.data_dir, "acme/app");
    assert_eq!(
        request.env.get("GH_CONFIG_DIR").map(String::as_str),
        Some(gh_dir.to_string_lossy().as_ref())
    );
    let hosts = std::fs::read_to_string(gh_dir.join("hosts.yml")).unwrap();
    assert!(hosts.contains("oauth_token: ghs_app"), "{hosts}");
    // A run in an account home of its own choosing keeps it.
    let mut request = run_request();
    request.cwd = clone.to_string_lossy().into_owned();
    request
        .env
        .insert("GH_CONFIG_DIR".into(), "/elsewhere".into());
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert_eq!(
        request.env.get("GH_CONFIG_DIR").map(String::as_str),
        Some("/elsewhere")
    );
    // The person's own `gh auth login` on the machine wins.
    let own = rig.home.join(".config/gh");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(
        own.join("hosts.yml"),
        "github.com:\n    user: octo\n    git_protocol: https\n",
    )
    .unwrap();
    let mut request = run_request();
    request.cwd = clone.to_string_lossy().into_owned();
    broker
        .prepare(HarnessId::ClaudeCode, &mut request)
        .await
        .unwrap();
    assert!(
        !request.env.contains_key("GH_CONFIG_DIR"),
        "{:?}",
        request.env.keys()
    );
}

fn env_has_token(env: &std::collections::BTreeMap<String, String>) -> bool {
    env.values().any(|v| v.contains("ghs_app"))
}
