//! Computers a session goes on from and to: real engines on local
//! repositories, with an agent that only answers. Nothing here reads a real
//! sign-in, runs a real agent or needs the network.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use halterio_doc::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use halterio_engine::registry::{HarnessRegistry, RunEnvironment};
use halterio_engine::{EdgeConfig, EngineCore};
use halterio_harness::{Harness, HarnessError, RunControls};
use halterio_proto::chat_continuation::{ContinuationAnswer, ContinuationRefusal, ContinuedChat};
use halterio_proto::{
    AgentAccount, AgentEvent, Chat, ChatConfig, Device, DoneStatus, HarnessId, Model,
    ReasoningLevel, RunRequest, SandboxLevel, Space, SteeringMode,
};
use halterio_rpc::{
    HostRelay, HostRelayConfig, LinkCache, LinkCacheConfig, RpcClient, RpcError, RpcReply,
    RpcService, StaticToken, methods,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::device_room::FakeDeviceRoom;
use crate::test_git::{self, Origin, git, output, refs};

const WAIT: Duration = Duration::from_secs(60);
/// The agent sessions here run on: one Halterio doesn't sign in to, so only
/// the tests about sign-ins have to think of one.
pub const AGENT: HarnessId = HarnessId::OhMyPi;

/// The home folder of everything in this process: no sign-in, no git
/// settings of whoever runs the tests. It is there while a [`Home`] is.
static HOME: LazyLock<PathBuf> = LazyLock::new(|| {
    let home = std::env::temp_dir().join(format!("halterio-continuation-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let home = test_git::real(&home);
    // SAFETY: every test here goes through this before it starts an engine or
    // a git, and nothing changes the environment afterwards.
    unsafe {
        for name in ["HOME", "USERPROFILE"] {
            std::env::set_var(name, &home);
        }
        std::env::set_var("CLAUDE_CONFIG_DIR", home.join("claude"));
        std::env::set_var("CODEX_HOME", home.join("codex"));
        std::env::set_var("AGY_ACP_FORCE_FILE_STORAGE", "true");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        // A turn about to go again stays about to, however slow the test is.
        std::env::set_var("HALTERIO_TURN_RETRY_DELAYS_MS", "3600000");
        for name in [
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "GROK_HOME",
            "COPILOT_HOME",
        ] {
            std::env::remove_var(name);
        }
    }
    home
});

static AT_HOME: Mutex<usize> = Mutex::new(0);

/// Keeps [`HOME`] there; the last one takes it away.
pub struct Home(());

impl Home {
    fn new() -> Self {
        let mut there = AT_HOME.lock().unwrap_or_else(|held| held.into_inner());
        if *there == 0 {
            std::fs::create_dir_all(&*HOME).unwrap();
            // This person's git takes folders and runs what an `ext::`
            // address says, always. Another computer's address may do
            // neither, so what is cloned here comes over "ssh".
            let config = "[protocol \"file\"]\n\tallow = always\n\
                [protocol \"ext\"]\n\tallow = always\n\
                [ssh]\n\tvariant = simple\n\
                [core]\n\tsshCommand = \"f() { eval \\\"$2\\\"; }; f\"\n";
            std::fs::write(HOME.join(".gitconfig"), config).unwrap();
        }
        *there += 1;
        Self(())
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let mut there = AT_HOME.lock().unwrap_or_else(|held| held.into_inner());
        *there -= 1;
        if *there == 0 {
            let _ = std::fs::remove_dir_all(&*HOME);
        }
    }
}

/// An address that isn't a folder's and reads `bare`.
#[cfg(unix)]
fn network(bare: &Path) -> String {
    format!("ssh://here{}", bare.display())
}

/// Every clone of `url` in this process reads `bare` instead.
#[cfg(unix)]
pub fn serve(url: &str, bare: &Path) {
    // Git lets one at a time write it, and doesn't wait.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|held| held.into_inner());
    let key = format!("url.{}.insteadOf", network(bare));
    git(&HOME, &["config", "--global", "--add", &key, url]);
}

/// `clone`'s origin is `url`, an ssh one that reaches `bare`.
#[cfg(unix)]
pub fn over_ssh(clone: &Path, url: &str, bare: &Path) {
    git(clone, &["remote", "set-url", "origin", url]);
    let command = format!("f() {{ git upload-pack '{}'; }}; f", bare.display());
    git(clone, &["config", "core.sshCommand", &command]);
    git(clone, &["config", "ssh.variant", "simple"]);
}

/// Answers at once, unless told to hang, and hands on what it was asked.
struct Agent {
    id: HarnessId,
    switches: Arc<Switches>,
    runs: mpsc::UnboundedSender<RunRequest>,
}

/// What a computer's agents can do, changed as a test goes.
pub struct Switches {
    pub installed: AtomicBool,
    pub holds_levels: AtomicBool,
    pub hangs: AtomicBool,
    /// Its turns end on the provider being overloaded.
    pub fails: AtomicBool,
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Agent"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn enforces_sandbox(&self) -> bool {
        self.switches.holds_levels.load(Ordering::SeqCst)
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    fn installed(&self) -> bool {
        self.switches.installed.load(Ordering::SeqCst)
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let _ = self.runs.send(request);
        if self.switches.hangs.load(Ordering::SeqCst) {
            return Ok(futures::stream::pending().boxed());
        }
        if self.switches.fails.load(Ordering::SeqCst) {
            let overloaded = AgentEvent::Done {
                status: DoneStatus::Errored,
                result: None,
                error: Some("The provider is overloaded right now".into()),
                session_id: None,
            };
            return Ok(futures::stream::iter([Ok(overloaded)]).boxed());
        }
        Ok(futures::stream::iter([
            Ok(AgentEvent::TextDelta {
                text: "Answer".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("native".into()),
            }),
        ])
        .boxed())
    }
}

/// The sign-ins a computer says it has, and the GitHub access it is asked
/// for.
#[derive(Default)]
pub struct Environment {
    pub accounts: Mutex<Vec<AgentAccount>>,
    pub github: Mutex<Vec<String>>,
}

#[async_trait]
impl RunEnvironment for Environment {
    async fn prepare(&self, _: HarnessId, _: &mut RunRequest) -> Result<(), String> {
        Ok(())
    }
    async fn github_access(&self, repo: &str) -> Result<(), String> {
        self.github.lock().unwrap().push(repo.to_owned());
        Ok(())
    }
    async fn add_accounts(&self, accounts: &mut Vec<AgentAccount>, _: Option<&Path>) {
        accounts.extend(self.accounts.lock().unwrap().iter().cloned());
    }
}

#[derive(Clone)]
pub struct App(Arc<RpcClient>);

impl App {
    fn of(core: &EngineCore) -> Self {
        Self(Arc::new(halterio_rpc::memory_client(core.rpc_service())))
    }

    pub fn call(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send + use<> {
        let client = self.0.clone();
        async move { client.call(method, params).await }
    }

    pub fn subscribe(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<mpsc::Receiver<Value>, RpcError>> + Send + use<> {
        let client = self.0.clone();
        async move { client.subscribe(method, params).await }
    }
}

pub struct Computer {
    pub data: PathBuf,
    pub core: EngineCore,
    app: Mutex<App>,
    pub agent: Arc<Switches>,
    pub signed_in: Arc<Environment>,
    runs: tokio::sync::Mutex<mpsc::UnboundedReceiver<RunRequest>>,
}

pub async fn computer(root: &Path, name: &str) -> Computer {
    computer_with(root, name, None).await
}

/// `edge`: where it is signed in.
pub async fn computer_with(root: &Path, name: &str, edge: Option<String>) -> Computer {
    let agent = Arc::new(Switches {
        installed: AtomicBool::new(true),
        holds_levels: AtomicBool::new(true),
        hangs: AtomicBool::new(false),
        fails: AtomicBool::new(false),
    });
    let (sender, runs) = mpsc::unbounded_channel();
    let registry = HarnessRegistry::new();
    for id in [AGENT, HarnessId::Codex] {
        registry.register(Arc::new(Agent {
            id,
            switches: agent.clone(),
            runs: sender.clone(),
        }));
    }
    let signed_in = Arc::new(Environment::default());
    registry.set_run_environment(signed_in.clone());
    let data = root.join(format!("{name} data"));
    std::fs::create_dir_all(&data).unwrap();
    let data = test_git::real(&data);
    let edge = edge.map(|url| EdgeConfig::with_static_token(url, "dev-user"));
    let core = EngineCore::assemble(&data, Arc::new(registry), AGENT, edge).unwrap();
    core.workspace.rename_device(&core.device_id, name).unwrap();
    // Never the person's own `~/.halterio/worktrees`.
    let worktrees = data.join("worktrees").to_string_lossy().into_owned();
    core.repos
        .set_worktree_settings(halterio_proto::WorktreeSettings {
            use_custom_directory: true,
            custom_directory: Some(worktrees),
        })
        .await
        .unwrap();
    core.start_remote_access().await;
    let app = Mutex::new(App::of(&core));
    Computer {
        data,
        core,
        app,
        agent,
        signed_in,
        runs: tokio::sync::Mutex::new(runs),
    }
}

pub async fn within<F: std::future::Future>(what: &str, future: F) -> F::Output {
    tokio::time::timeout(WAIT, future)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

pub async fn wait_for<T>(
    stream: &mut mpsc::Receiver<Value>,
    what: &str,
    mut found: impl FnMut(&Value) -> Option<T>,
) -> T {
    within(what, async {
        loop {
            let item = stream.recv().await;
            let item = item.unwrap_or_else(|| panic!("the stream ended before {what}"));
            if let Some(found) = found(&item) {
                return found;
            }
        }
    })
    .await
}

pub fn account(harness: HarnessId, sign_in_needed: bool) -> AgentAccount {
    serde_json::from_value(json!({
        "id": "work", "harness": harness, "email": "someone@example.com", "planLabel": null,
        "active": true, "signInNeeded": sign_in_needed,
    }))
    .unwrap()
}

pub fn config(harness: HarnessId, sandbox: SandboxLevel) -> ChatConfig {
    ChatConfig {
        harness,
        model: Some("large".into()),
        reasoning: None,
        model_options: Default::default(),
        sandbox,
        account: Some("work".into()),
    }
}

pub fn message(id: &str, role: MessageRole, text: &str) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: format!("{id}-text"),
            text: text.into(),
        }],
        created_at: 1,
        device_id: "device".into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

/// What a refusal must not change: the session, its transcript, its
/// checkout and every ref.
#[derive(Debug, PartialEq)]
pub struct Seen {
    row: Option<Chat>,
    entries: Vec<SessionMessageEntry>,
    git: Vec<String>,
}

/// The sessions and worktrees a computer has.
#[derive(Debug, PartialEq)]
pub struct Made {
    chats: Vec<String>,
    worktrees: Vec<PathBuf>,
    branches: Vec<String>,
}

impl Computer {
    /// The app on this computer.
    pub fn app(&self) -> App {
        self.app.lock().unwrap().clone()
    }

    /// The way to the account's other computers. The app comes back after
    /// it, as only a service made later has it.
    pub fn set_links(&self, links: Arc<LinkCache>) {
        self.core.set_links(links);
        *self.app.lock().unwrap() = App::of(&self.core);
    }

    pub fn id(&self) -> String {
        self.core.device_id.clone()
    }

    pub fn project(&self, id: &str, path: &Path) {
        let path = path.to_string_lossy();
        self.core
            .workspace
            .create_space(id, &self.core.device_id, &path, None, true)
            .unwrap();
    }

    pub fn spaces(&self) -> Vec<Space> {
        let mut spaces = self.core.workspace.read_spaces().unwrap();
        spaces.retain(|space| space.device_id == self.core.device_id);
        spaces
    }

    pub fn chat(&self, id: &str) -> Option<Chat> {
        self.core.workspace.chat(id).unwrap()
    }

    /// `change` made to session `id`'s row.
    pub fn change(&self, id: &str, change: impl FnOnce(&mut Chat)) {
        let mut row = self.chat(id).unwrap();
        change(&mut row);
        self.core.workspace.import_chat_row(&row).unwrap();
    }

    pub fn entries(&self, id: &str) -> Vec<SessionMessageEntry> {
        let doc = self.core.doc_host.open(id).unwrap();
        doc.doc().read_entries().unwrap()
    }

    pub fn ids(&self, id: &str) -> Vec<String> {
        self.entries(id).into_iter().map(|e| e.id).collect()
    }

    pub fn say(&self, chat: &str, entry: &SessionMessageEntry) {
        let doc = self.core.doc_host.open(chat).unwrap();
        doc.doc().push_message(entry).unwrap();
    }

    /// An idle session in `folder` with one exchange in it.
    pub fn session(&self, id: &str, folder: &Path, config: ChatConfig) {
        let folder = folder.to_string_lossy().into_owned();
        let workspace = &self.core.workspace;
        let space = self.spaces().first().map(|space| space.id.clone());
        workspace
            .create_chat_with_parent(
                id,
                space.as_deref(),
                Some(&self.core.device_id),
                Some(config),
                Some(folder),
                None,
            )
            .unwrap();
        workspace.rename_chat(id, "Fix login").unwrap();
        self.say(id, &message("u1", MessageRole::User, "fix the login"));
        self.say(
            id,
            &message("a1", MessageRole::Assistant, "Shall I add a test?"),
        );
    }

    pub fn seen(&self, chat: &str) -> Seen {
        // The engine notes a checkout's id and branch by itself.
        let row = self.chat(chat).map(|row| Chat {
            checkout_id: None,
            branch: None,
            ..row
        });
        let folder = row.as_ref().and_then(|row| row.cwd.clone());
        let folder = PathBuf::from(folder.unwrap_or_default());
        let mut git = Vec::new();
        if folder.is_dir()
            && output(&folder, &["rev-parse", "--git-dir"])
                .status
                .success()
        {
            git.push(refs(&folder));
            for args in [
                &["rev-parse", "-q", "--verify", "HEAD"][..],
                &["status", "--porcelain"],
                &["worktree", "list", "--porcelain"],
                &["stash", "list"],
            ] {
                let said = output(&folder, args).stdout;
                git.push(String::from_utf8_lossy(&said).into_owned());
            }
        }
        Seen {
            row,
            entries: self.entries(chat),
            git,
        }
    }

    pub fn made(&self) -> Made {
        let mut chats: Vec<_> = self.core.workspace.read_chats().unwrap();
        chats.retain(|chat| chat.device_id == self.core.device_id);
        let under = |folder: PathBuf| -> Vec<PathBuf> {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect()
        };
        let mut worktrees: Vec<_> = under(self.data.join("worktrees"))
            .into_iter()
            .flat_map(under)
            .collect();
        worktrees.sort();
        let branches = self.spaces().into_iter().flat_map(|space| {
            let ours = ["branch", "--list", "halterio/*", "--format=%(refname)"];
            let said = output(Path::new(&space.path), &ours).stdout;
            let said = String::from_utf8_lossy(&said).into_owned();
            said.lines().map(str::to_owned).collect::<Vec<_>>()
        });
        Made {
            branches: branches.collect(),
            chats: chats.into_iter().map(|chat| chat.id).collect(),
            worktrees,
        }
    }

    /// `ContinueChat` from this computer's app.
    pub async fn ask(&self, params: Value) -> Result<ContinuedChat, ContinuationRefusal> {
        let answer = within(
            "the continuation",
            self.app().call(methods::CONTINUE_CHAT, params),
        );
        let answer: ContinuationAnswer<ContinuedChat> =
            serde_json::from_value(answer.await.unwrap()).unwrap();
        answer.into_result()
    }

    /// `prompt` in session `chat` on `host`, sent from this computer's app,
    /// and what the agent there was asked.
    pub async fn send(&self, host: &Computer, chat: &Chat, prompt: &str) -> RunRequest {
        let config = chat.config.clone().unwrap();
        let request = json!({
            "prompt": prompt, "cwd": chat.cwd, "harness": config.harness,
            "sandbox": config.sandbox, "autoApprove": true,
        });
        let command = json!({
            "kind": "run", "request": request, "messageId": uuid::Uuid::new_v4().to_string(),
        });
        self.app()
            .call(
                methods::QUEUE_COMMAND,
                json!({ "chatId": chat.id, "targetDeviceId": host.id(), "command": command }),
            )
            .await
            .unwrap();
        let run = within("the agent's turn", async {
            host.runs.lock().await.recv().await
        });
        let run = run.await.unwrap();
        let mut statuses = host.core.sessions.watch_sessions();
        within("the turn's end", async {
            while host.core.sessions.turn_in_flight(&chat.id) {
                statuses.changed().await.unwrap();
            }
        })
        .await;
        run
    }

    /// Start a turn in `chat` that doesn't end.
    pub async fn work(&self, chat: &str) {
        self.agent.hangs.store(true, Ordering::SeqCst);
        let row = self.chat(chat).unwrap();
        let request = serde_json::from_value(json!({
            "prompt": "go", "cwd": row.cwd, "harness": AGENT, "sandbox": "danger-full-access",
            "autoApprove": true,
        }));
        let mut statuses = self.core.sessions.watch_sessions();
        self.core
            .sessions
            .dispatch(chat, AGENT, request.unwrap(), None)
            .await
            .unwrap();
        statuses
            .wait_for(|sessions| {
                sessions.iter().any(|session| {
                    session.chat_id == chat
                        && session.status == halterio_proto::SessionStatus::Working
                })
            })
            .await
            .unwrap();
    }

    /// What the app here calls `other`.
    pub async fn name_of(&self, other: &Computer) -> String {
        let rows = self.app().subscribe(methods::WATCH_DEVICES, json!({}));
        let (mut rows, id) = (rows.await.unwrap(), other.id());
        wait_for(&mut rows, "the computer's row", |rows| {
            let row = rows.as_array()?.iter().find(|row| row["id"] == id.as_str());
            Some(row?["name"].as_str()?.to_owned())
        })
        .await
    }

    /// No agent here was asked for anything.
    pub async fn ran_nothing(&self) -> bool {
        self.runs.lock().await.try_recv().is_err()
    }
}

/// `host` offers Direct Link; the pairing link.
pub async fn offer(host: &Computer) -> String {
    // The setting takes no port 0, and something else can take a free one
    // before the engine does: then another.
    let mut tries = 0;
    loop {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let status = host.app().call(
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": port }),
        );
        let status = status.await.unwrap();
        if status["listening"] == true {
            break;
        }
        tries += 1;
        assert!(tries < 10, "{status}");
    }
    let offer = host.app().call(methods::BEGIN_PAIRING, json!({})).await;
    offer.unwrap()["uri"].as_str().unwrap().to_owned()
}

/// The computers paired with `host` have a link to it, or lose it.
pub async fn remote_access(host: &Computer, on: bool) {
    let set = json!({ "enabled": on });
    let status = host.app().call(methods::SET_REMOTE_ACCESS, set);
    assert_eq!(status.await.unwrap()["listening"], on);
}

/// `controller`'s link to `host`, which it paired with, is up.
pub async fn connected(controller: &Computer, host: &Computer) {
    let mut hosts = controller
        .app()
        .subscribe(methods::WATCH_REMOTE_HOSTS, json!({}))
        .await
        .unwrap();
    let id = host.id();
    wait_for(&mut hosts, "a live link", |view| {
        let hosts = view["hosts"].as_array()?;
        let connected = |row: &&Value| row["id"] == id.as_str() && row["state"] == "connected";
        hosts.iter().find(connected).map(drop)
    })
    .await;
}

/// `controller` pairs with `host`, which gives it `scopes`.
pub async fn pair_with(controller: &Computer, host: &Computer, scopes: &[&str]) {
    let link = offer(host).await;
    let mut events = controller
        .app()
        .subscribe(methods::ADD_REMOTE_HOST, json!({ "link": link }))
        .await
        .unwrap();
    let approving = async {
        let mut requests = host
            .app()
            .subscribe(methods::WATCH_PAIRING_REQUESTS, json!({}))
            .await
            .unwrap();
        let pending = wait_for(&mut requests, "a pairing request", |view| {
            (!view["pending"].is_null()).then(|| view["pending"].clone())
        })
        .await;
        let approval = json!({
            "requestId": pending["requestId"],
            "scopes": scopes,
            "fingerprintConfirmed": pending["confirmFingerprint"],
        });
        host.app()
            .call(methods::APPROVE_PAIRING, approval)
            .await
            .unwrap();
    };
    let paired = wait_for(&mut events, "the pairing", |event| {
        (event["event"] != "waiting").then(|| event.clone())
    });
    let (paired, ()) = tokio::join!(paired, approving);
    assert_eq!(paired["event"], "paired", "{paired}");
    connected(controller, host).await;
    let id = host.id();
    // Its name, and its sessions, come with its rows.
    let mut chats = controller
        .app()
        .subscribe(methods::WATCH_CHATS, json!({}))
        .await
        .unwrap();
    let hosted = host.made().chats;
    wait_for(&mut chats, "the paired computer's sessions", |rows| {
        let rows = rows.as_array()?;
        let here = |id: &String| rows.iter().any(|row| row["id"] == id.as_str());
        hosted.iter().all(here).then_some(())
    })
    .await;
    let mut devices = controller
        .app()
        .subscribe(methods::WATCH_DEVICES, json!({}))
        .await
        .unwrap();
    wait_for(&mut devices, "the paired computer's row", |rows| {
        let rows = rows.as_array()?;
        rows.iter().find(|row| row["id"] == id.as_str()).map(drop)
    })
    .await;
}

pub async fn pair(controller: &Computer, host: &Computer) {
    let scopes = ["observe", "drive", "review", "workspace"];
    pair_with(controller, host, &scopes).await;
}

/// What a call to a computer behind a [`Door`] meets.
pub enum Meet {
    Pass,
    /// The engine there doesn't have the method yet.
    Older,
    /// The connection drops before it hears of it.
    Gone,
    /// It does it, but the connection drops before the answer.
    LoseTheAnswer,
    /// It does it once this is notified.
    Once(Arc<Notify>),
    Fail(&'static str),
    /// It does it, and then this is all that arrives.
    DoAndFail(&'static str),
    /// It answers, and this is what becomes of the answer.
    Change(fn(&mut Value)),
}

type Rule = Arc<dyn Fn(&str, &Value) -> Meet + Send + Sync>;

/// A computer of the account behind the relay, whose answers a test can
/// change, and which can go away.
pub struct Door {
    pub relay: Arc<FakeDeviceRoom>,
    rule: Arc<Mutex<Rule>>,
    /// What got through, in order: the method and what came with it.
    pub calls: Arc<Mutex<Vec<(String, Value)>>>,
    host: Mutex<Option<HostRelay>>,
}

struct Behind {
    service: Arc<dyn RpcService>,
    relay: Arc<FakeDeviceRoom>,
    rule: Arc<Mutex<Rule>>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

#[async_trait]
impl RpcService for Behind {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if !halterio_rpc::is_liveness_probe(method, &params) {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_owned(), params.clone()));
        }
        let rule = self.rule.lock().unwrap().clone();
        match rule(method, &params) {
            Meet::Pass => self.service.handle(method, params).await,
            Meet::Older => Err(RpcError::UnknownMethod(method.to_owned())),
            Meet::Fail(why) => Err(RpcError::Failed(why.into())),
            Meet::DoAndFail(why) => {
                self.service.handle(method, params).await?;
                Err(RpcError::Failed(why.into()))
            }
            Meet::Change(change) => match self.service.handle(method, params).await? {
                RpcReply::Value(mut answer) => {
                    change(&mut answer);
                    Ok(RpcReply::Value(answer))
                }
                stream => Ok(stream),
            },
            Meet::Once(may) => {
                may.notified().await;
                self.service.handle(method, params).await
            }
            Meet::Gone => {
                self.relay.drop_clients();
                std::future::pending().await
            }
            Meet::LoseTheAnswer => {
                self.service.handle(method, params).await?;
                self.relay.drop_clients();
                std::future::pending().await
            }
        }
    }
}

impl Door {
    pub fn rule(&self, rule: impl Fn(&str, &Value) -> Meet + Send + Sync + 'static) {
        *self.rule.lock().unwrap() = Arc::new(rule);
    }

    pub fn open(&self) {
        self.rule(|_, _| Meet::Pass);
    }

    pub fn calls_of(&self, method: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|(call, _)| call == method).count()
    }

    pub fn close_down(&self) {
        drop(self.host.lock().unwrap().take());
        self.relay.drop_host();
    }
}

/// `host` is another computer of `controller`'s account.
pub async fn behind_the_relay(controller: &Computer, host: &Computer) -> Door {
    let relay = Arc::new(FakeDeviceRoom::start().await);
    let rule: Arc<Mutex<Rule>> = Arc::new(Mutex::new(Arc::new(|_, _| Meet::Pass)));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let service = Arc::new(Behind {
        service: host.core.relay_service(),
        relay: relay.clone(),
        rule: rule.clone(),
        calls: calls.clone(),
    });
    let token = Arc::new(StaticToken("test-user".into()));
    let config = HostRelayConfig::new(relay.url.clone(), host.id(), token.clone());
    let serving = HostRelay::spawn(config, service, Arc::new(|_| true));
    joined(&relay).await;
    row_of(controller, host, Vec::new());
    let mut config = LinkCacheConfig::new(relay.url.clone(), token);
    config.cooldown_base = Duration::ZERO;
    controller.set_links(LinkCache::new(config));
    Door {
        relay,
        rule,
        calls,
        host: Mutex::new(Some(serving)),
    }
}

pub async fn joined(relay: &FakeDeviceRoom) {
    within("the host's relay", async {
        while !relay.host_connected() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// `host`'s row in `controller`'s account registry.
pub fn row_of(controller: &Computer, host: &Computer, capabilities: Vec<String>) {
    let row = host.core.workspace.read_devices().unwrap();
    let row = row.into_iter().find(|row| row.id == host.id()).unwrap();
    controller.core.workspace.upsert_device_row(&Device {
        capabilities,
        last_seen_at: None,
        ..row
    });
}

/// A session "main" on `from`, on a clean, pushed commit, and another
/// computer.
pub struct World {
    pub home: Home,
    pub dir: tempfile::TempDir,
    pub origin: Origin,
    pub from: Computer,
    pub to: Computer,
}

/// `to` has a clone of its own, a project of it.
pub async fn world() -> World {
    let world = world_without_project().await;
    world.to.project("project", &world.origin.clone_as("here"));
    world
}

pub async fn world_without_project() -> World {
    world_with(None, &[]).await
}

/// `edge`: where the source is signed in. `files` are in its data folder
/// before its engine starts.
pub async fn world_with(edge: Option<String>, files: &[(&str, Value)]) -> World {
    let home = Home::new();
    let dir = tempfile::tempdir().unwrap();
    let origin = test_git::origin(dir.path());
    let data = dir.path().join("Mac mini data");
    std::fs::create_dir(&data).unwrap();
    for (name, value) in files {
        let file = data.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, value.to_string()).unwrap();
    }
    let from = computer_with(dir.path(), "Mac mini", edge).await;
    let to = computer(dir.path(), "Studio").await;
    from.project("project", &origin.project);
    from.session(
        "main",
        &origin.project,
        config(AGENT, SandboxLevel::DangerFullAccess),
    );
    World {
        home,
        dir,
        origin,
        from,
        to,
    }
}

impl World {
    /// `to`'s own clone ([`world`]).
    pub fn here(&self) -> PathBuf {
        test_git::real(self.dir.path()).join("here")
    }

    /// The session's origin is one another computer may name: not a folder.
    #[cfg(unix)]
    pub fn origin_can_be_cloned(&self) {
        let address = network(&self.origin.bare);
        let project = &self.origin.project;
        git(project, &["remote", "set-url", "origin", &address]);
    }

    pub fn head(&self) -> String {
        git(&self.origin.project, &["rev-parse", "HEAD"])
    }

    pub fn to_studio(&self) -> Value {
        json!({ "chatId": "main", "toDeviceId": self.to.id() })
    }

    /// Asked from the source's app, it refuses and changes nothing on
    /// either computer.
    pub async fn refuses(&self) -> ContinuationRefusal {
        self.refuses_to(self.to_studio()).await
    }

    pub async fn refuses_to(&self, params: Value) -> ContinuationRefusal {
        let look = || {
            let both = (self.from.made(), self.to.made());
            (self.from.seen("main"), both)
        };
        let before = look();
        let answer = self.from.ask(params).await;
        let refusal = answer.expect_err("refused");
        assert_eq!(before, look(), "{refusal:?} changed something");
        refusal
    }

    /// The source's engine ends and starts again on the same data.
    pub async fn restart_source(self) -> Self {
        let World {
            home,
            dir,
            origin,
            from,
            to,
        } = self;
        from.core.shutdown().await;
        drop(from);
        let from = computer(dir.path(), "Mac mini").await;
        World {
            home,
            dir,
            origin,
            from,
            to,
        }
    }

    pub async fn shutdown(self) {
        self.from.core.shutdown().await;
        self.to.core.shutdown().await;
    }
}
