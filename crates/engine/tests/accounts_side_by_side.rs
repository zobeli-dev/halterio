//! Q11: several accounts of one agent at once. Each Claude Code / Codex
//! account is a config home of its own, so two chats on two accounts of the
//! same agent run at the same time, each with its own `CLAUDE_CONFIG_DIR` /
//! `CODEX_HOME`. A run's account is the session's pick, else its project's
//! pin, else the one in use (docs/design/quality-of-life.md, Q11).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use halterio_engine::{AgentAccounts, AgentAccountsConfig, EngineCore, HarnessRegistry};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use tokio::sync::Notify;

type Seen = Arc<Mutex<Vec<(String, RunRequest)>>>;

/// Records each run's request (with the env the host filled in) and holds
/// the turn open until released, so runs overlap.
struct Fake {
    id: HarnessId,
    seen: Seen,
    gate: Arc<Notify>,
    /// Whose models it lists: one, named after the home it asks from.
    home: Option<PathBuf>,
}

#[async_trait]
impl Harness for Fake {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "fake"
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
        let id = match &self.home {
            Some(home) => format!("{}-model", home.file_name().unwrap().to_string_lossy()),
            None => "own-model".into(),
        };
        Ok(vec![Model {
            label: id.clone(),
            id,
            description: None,
            reasoning_levels: vec![],
            options: vec![],
        }])
    }
    fn for_account_home(&self, home: &Path) -> Option<Arc<dyn Harness>> {
        Some(Arc::new(Fake {
            id: self.id,
            seen: self.seen.clone(),
            gate: self.gate.clone(),
            home: Some(home.to_owned()),
        }))
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let label = request.prompt.clone();
        self.seen.lock().unwrap().push((label, request));
        let gate = self.gate.clone();
        Ok(futures::stream::once(async move {
            gate.notified().await;
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })
        })
        .boxed())
    }
}

struct Rig {
    core: EngineCore,
    seen: Seen,
    gate: Arc<Notify>,
    accounts: AgentAccounts,
    config: AgentAccountsConfig,
    _dir: tempfile::TempDir,
}

const WORK: &str = "aaaaaaaaaaaaaaaa";
const PERSONAL: &str = "bbbbbbbbbbbbbbbb";
const DEFAULT: &str = "0000000000000000";

fn write(path: &Path, value: serde_json::Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, value.to_string()).unwrap();
}

fn fake_id_token(email: &str, account: &str) -> String {
    use base64::Engine as _;
    let claims = serde_json::json!({
        "email": email,
        "https://api.openai.com/auth": {
            "chatgpt_account_id": account,
            "chatgpt_user_id": format!("user-{account}"),
            "chatgpt_plan_type": "plus",
        }
    });
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!(
        "{}.{}.sig",
        b64.encode(br#"{"alg":"none"}"#),
        b64.encode(claims.to_string())
    )
}

fn codex_auth(email: &str, account: &str) -> serde_json::Value {
    serde_json::json!({
        "tokens": {
            "id_token": fake_id_token(email, account),
            "access_token": format!("at-{account}"),
            "account_id": account,
        }
    })
}

fn claude_login(email: &str, uuid: &str) -> serde_json::Value {
    serde_json::json!({ "oauthAccount": { "emailAddress": email, "accountUuid": uuid } })
}

/// Two Claude accounts besides the device's own (work in use) and one
/// Codex account besides the device's own.
fn seed_accounts(config: &AgentAccountsConfig) {
    let root = config.data_dir.join("agent-accounts");
    write(
        &config.claude_config_file,
        claude_login("me@home.dev", "uuid-me"),
    );
    let record = |id: &str, key: &str, email: &str| {
        serde_json::json!({
            "id": id,
            "createdAt": 1,
            "accountKey": key,
            "profile": { "email": email, "authKind": "oauth" },
        })
    };
    write(
        &root.join("claude-code/accounts.json"),
        serde_json::json!({
            "inUse": WORK,
            "slotsMigrated": true,
            "accounts": [
                record(WORK, "uuid-work", "me@work.dev"),
                record(PERSONAL, "uuid-personal", "me@personal.dev"),
            ],
        }),
    );
    for (id, email, uuid) in [
        (WORK, "me@work.dev", "uuid-work"),
        (PERSONAL, "me@personal.dev", "uuid-personal"),
    ] {
        write(
            &root.join("claude-code/homes").join(id).join(".claude.json"),
            claude_login(email, uuid),
        );
    }
    write(
        &config.codex_home.join("auth.json"),
        codex_auth("me@home.dev", "acct-home"),
    );
    write(
        &root.join("codex/accounts.json"),
        serde_json::json!({
            "slotsMigrated": true,
            "accounts": [record(WORK, "user-acct-work::acct-work", "me@work.dev")],
        }),
    );
    write(
        &root.join("codex/homes").join(WORK).join("auth.json"),
        codex_auth("me@work.dev", "acct-work"),
    );
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let seen: Seen = Arc::default();
    let gate = Arc::new(Notify::new());
    let registry = Arc::new(HarnessRegistry::new());
    for id in [HarnessId::ClaudeCode, HarnessId::Codex] {
        registry.register(Arc::new(Fake {
            id,
            seen: seen.clone(),
            gate: gate.clone(),
            home: None,
        }));
    }
    let core = EngineCore::assemble(
        &dir.path().join("engine"),
        registry.clone(),
        HarnessId::ClaudeCode,
        None,
    )
    .unwrap();
    // Never the machine's real logins: accounts in the temp dir.
    let config = AgentAccountsConfig::isolated(&dir.path().join("accounts"));
    seed_accounts(&config);
    let accounts = AgentAccounts::new(config.clone());
    registry.set_account_homes(Arc::new(accounts.clone()));
    core.workspace
        .create_space("space-app", &core.device_id, "/tmp/app", None, false)
        .unwrap();
    Rig {
        core,
        seen,
        gate,
        accounts,
        config,
        _dir: dir,
    }
}

fn config(harness: HarnessId, account: Option<&str>) -> ChatConfig {
    ChatConfig {
        account: account.map(str::to_string),
        harness,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: SandboxLevel::WorkspaceWrite,
    }
}

fn request(harness: HarnessId, prompt: &str) -> RunRequest {
    RunRequest {
        account: None,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(harness),
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        resume: None,
        attachments: vec![],
        worktree: None,
        env: Default::default(),
    }
}

impl Rig {
    fn chat(&self, id: &str, space: Option<&str>, config: ChatConfig) {
        self.core
            .workspace
            .create_chat(
                id,
                space,
                Some(&self.core.device_id),
                Some(config),
                Some("/tmp".into()),
            )
            .unwrap();
    }

    async fn send(&self, chat: &str, harness: HarnessId) {
        self.core
            .sessions
            .dispatch(
                chat,
                harness,
                request(harness, chat),
                Some(format!("{chat}-m")),
            )
            .await
            .unwrap();
    }

    /// Wait until `count` runs have started (all still running).
    async fn started(&self, count: usize) -> Vec<(String, RunRequest)> {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.seen.lock().unwrap().len() < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("runs start");
        self.seen.lock().unwrap().clone()
    }

    fn seen_by(&self, chat: &str) -> RunRequest {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(label, _)| label == chat)
            .map(|(_, request)| request.clone())
            .unwrap_or_else(|| panic!("{chat} ran"))
    }

    fn claude_home(&self, id: &str) -> PathBuf {
        self.config
            .data_dir
            .join("agent-accounts/claude-code/homes")
            .join(id)
    }

    fn codex_home(&self, id: &str) -> PathBuf {
        self.config
            .data_dir
            .join("agent-accounts/codex/homes")
            .join(id)
    }

    fn release(&self) {
        self.gate.notify_waiters();
    }
}

fn env<'a>(request: &'a RunRequest, name: &str) -> Option<&'a str> {
    request.env.get(name).map(String::as_str)
}

#[tokio::test]
async fn two_accounts_of_one_agent_run_at_the_same_time_each_in_its_own_home() {
    let rig = rig();
    rig.chat(
        "claude-work",
        None,
        config(HarnessId::ClaudeCode, Some(WORK)),
    );
    rig.chat(
        "claude-personal",
        None,
        config(HarnessId::ClaudeCode, Some(PERSONAL)),
    );
    rig.chat("codex-work", None, config(HarnessId::Codex, Some(WORK)));
    rig.chat("codex-own", None, config(HarnessId::Codex, Some(DEFAULT)));
    rig.send("claude-work", HarnessId::ClaudeCode).await;
    rig.send("claude-personal", HarnessId::ClaudeCode).await;
    rig.send("codex-work", HarnessId::Codex).await;
    rig.send("codex-own", HarnessId::Codex).await;
    // All four are running at once: nothing finished before the release.
    let running = rig.started(4).await;
    assert_eq!(running.len(), 4);

    let work = rig.seen_by("claude-work");
    let personal = rig.seen_by("claude-personal");
    assert_eq!(work.account.as_deref(), Some(WORK));
    assert_eq!(personal.account.as_deref(), Some(PERSONAL));
    let work_home = rig.claude_home(WORK);
    let personal_home = rig.claude_home(PERSONAL);
    assert_eq!(env(&work, "CLAUDE_CONFIG_DIR"), work_home.to_str());
    assert_eq!(env(&personal, "CLAUDE_CONFIG_DIR"), personal_home.to_str());
    assert!(env(&work, "CODEX_HOME").is_none());

    let codex_work = rig.seen_by("codex-work");
    let codex_own = rig.seen_by("codex-own");
    let codex_work_home = rig.codex_home(WORK);
    assert_eq!(env(&codex_work, "CODEX_HOME"), codex_work_home.to_str());
    assert!(env(&codex_work, "CLAUDE_CONFIG_DIR").is_none());
    // The device's own login is the CLI's own default home: no variable.
    assert_eq!(codex_own.account.as_deref(), Some(DEFAULT));
    assert!(env(&codex_own, "CODEX_HOME").is_none());
    rig.release();
}

#[tokio::test]
async fn a_project_pin_applies_unless_the_session_picks_its_own() {
    let rig = rig();
    // No pick and no pin: the account in use (work, for Claude).
    rig.chat(
        "plain",
        Some("space-app"),
        config(HarnessId::ClaudeCode, None),
    );
    rig.send("plain", HarnessId::ClaudeCode).await;
    rig.started(1).await;
    assert_eq!(rig.seen_by("plain").account.as_deref(), Some(WORK));
    rig.release();

    // Pin the project (a space without a repository is its own project).
    let snapshot = rig
        .accounts
        .set_project_account("space-app", HarnessId::ClaudeCode, Some(PERSONAL))
        .await
        .unwrap();
    assert_eq!(snapshot.project_accounts.len(), 1);
    assert_eq!(snapshot.project_accounts[0].account_id, PERSONAL);
    rig.chat(
        "pinned",
        Some("space-app"),
        config(HarnessId::ClaudeCode, None),
    );
    rig.send("pinned", HarnessId::ClaudeCode).await;
    rig.chat(
        "picked",
        Some("space-app"),
        config(HarnessId::ClaudeCode, Some(DEFAULT)),
    );
    rig.send("picked", HarnessId::ClaudeCode).await;
    rig.chat("elsewhere", None, config(HarnessId::ClaudeCode, None));
    rig.send("elsewhere", HarnessId::ClaudeCode).await;
    rig.started(4).await;
    let pinned = rig.seen_by("pinned");
    assert_eq!(pinned.account.as_deref(), Some(PERSONAL));
    let personal_home = rig.claude_home(PERSONAL);
    assert_eq!(env(&pinned, "CLAUDE_CONFIG_DIR"), personal_home.to_str());
    // The session's own pick wins over the project's.
    let picked = rig.seen_by("picked");
    assert_eq!(picked.account.as_deref(), Some(DEFAULT));
    assert!(env(&picked, "CLAUDE_CONFIG_DIR").is_none());
    // Other projects keep the account in use.
    assert_eq!(rig.seen_by("elsewhere").account.as_deref(), Some(WORK));
    rig.release();

    // Removing the pinned account drops the pin with it.
    let snapshot = rig
        .accounts
        .forget(HarnessId::ClaudeCode, PERSONAL)
        .await
        .unwrap();
    assert!(snapshot.project_accounts.is_empty());
    // An agent with one login per device takes no pin.
    assert!(
        rig.accounts
            .set_project_account("space-app", HarnessId::Cursor, Some(WORK))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_pick_of_an_account_the_device_no_longer_has_falls_back() {
    let rig = rig();
    rig.chat(
        "gone",
        None,
        config(HarnessId::ClaudeCode, Some("cccccccccccccccc")),
    );
    rig.send("gone", HarnessId::ClaudeCode).await;
    rig.started(1).await;
    assert_eq!(rig.seen_by("gone").account.as_deref(), Some(WORK));
    rig.release();
    // A new chat whose row is still on its way: the request's own pick.
    let mut first = request(HarnessId::Codex, "fresh");
    first.account = Some(WORK.into());
    rig.core
        .sessions
        .dispatch("fresh", HarnessId::Codex, first, Some("fresh-m".into()))
        .await
        .ok();
    rig.started(2).await;
    assert_eq!(rig.seen_by("fresh").account.as_deref(), Some(WORK));
    rig.release();
}

/// DAN-119: `ListModels` is the list of the account a session would run on,
/// resolved like the run's.
#[tokio::test]
async fn the_model_list_is_the_one_of_the_account_a_session_runs_on() {
    let rig = rig();
    let client = halterio_rpc::memory_client(rig.core.rpc_service());
    let list = async |params: serde_json::Value| {
        client
            .call(halterio_rpc::methods::LIST_MODELS, params)
            .await
            .unwrap()
    };
    let offered = async |params: serde_json::Value| {
        let reply = list(params).await;
        reply[0]["id"].as_str().unwrap().to_owned()
    };
    let work = format!("{WORK}-model");
    let personal = format!("{PERSONAL}-model");
    // A client that names no account (an older app, the web app): the one
    // in use, not the CLI's own login.
    assert_eq!(
        offered(serde_json::json!({"harness": "claude-code"})).await,
        work
    );
    assert_eq!(
        offered(serde_json::json!({"harness": "codex"})).await,
        "own-model"
    );
    // The session's pick, and the project's pin under it.
    let pick = serde_json::json!({"harness": "claude-code", "account": PERSONAL});
    assert_eq!(offered(pick).await, personal);
    let own = serde_json::json!({"harness": "claude-code", "account": DEFAULT});
    assert_eq!(offered(own).await, "own-model");
    rig.accounts
        .set_project_account("space-app", HarnessId::ClaudeCode, Some(PERSONAL))
        .await
        .unwrap();
    let project = serde_json::json!({"harness": "claude-code", "project": "space-app"});
    assert_eq!(offered(project).await, personal);
    // An account this computer no longer has: what the run falls back to,
    // and the reply says whose list it is.
    let gone = serde_json::json!({
        "harness": "claude-code", "account": "cccccccccccccccc", "detail": true,
    });
    let reply = list(gone).await;
    assert_eq!(reply["account"], WORK);
    assert_eq!(reply["models"][0]["id"], work);
    assert_eq!(reply["fallback"], false);
    // Switching the account in use changes the list at once.
    rig.accounts.activate(HarnessId::Codex, WORK).await.unwrap();
    assert_eq!(offered(serde_json::json!({"harness": "codex"})).await, work);
    // Titles and commit messages run on the account in use too.
    let models = rig
        .core
        .registry
        .discover_models(HarnessId::Codex)
        .await
        .unwrap();
    assert_eq!(models[0].id, work);
}
