//! The Halterio bot on a computer (docs/design/halterio-bot.md §11.2–§11.4):
//! a task from Linear or GitHub comes in, the computer picks the project,
//! runs a session in a worktree of it, and reports back to the edge.
//!
//! - **Delivery.** Every task arrives as the local-only `DeliverBotTask`:
//!   from `halterio bot deliver --task-file` (the edge runs it on a Cloud
//!   computer), or from this engine's own fetch of
//!   `GET {edge}/bot/tasks/pending` when the device room says tasks wait
//!   (a `botTasks` frame) and on every connect ([`BotTasks::check_pending`]),
//!   which then acks each with its verdict. A task is taken once (`taskId`),
//!   and refused while tasks are off on this computer.
//! - **Settings.** [`BotTaskSettings`] per computer: off on a home computer
//!   and on on a Cloud computer until the person changes them, "Confirm
//!   first" off, automations' unattended worktree preset, the computer's
//!   default agent.
//! - **Project.** [`pick`]: sure, or a `question` listing up to five, whose
//!   answer (a follow-up) is matched the same way.
//! - **Session.** A new chat in a worktree of the project, held at the
//!   preset's level (AG-9), whose first message is the request with the
//!   context quoted as information ([`prompt`]). `conversation → chatId` is
//!   kept, so a follow-up is the person's next message there (queued behind
//!   a running turn, or the answer to the agent's question).
//! - **Confirm first.** The session opens with a question card, the one
//!   agents ask with (phones show it): Run or Decline. Declining is a
//!   `failed` event. The answer reaches [`answer_confirm`] through the
//!   chat's `RespondInput` command.
//! - **Pull request and review.** When the agent is done, [`review`] has the
//!   engine push its branch and open the pull request, and the other agent
//!   review it. The agent itself can't push.
//! - **Events.** `started`, `progress` (at most once a minute: the plan or
//!   the current step, never tool output), `question` (the agent's; a secret
//!   request only says to open the session), `finished` (the last summary,
//!   cut to 4,000 characters, and the session's pull request) and `failed`,
//!   through [`outbox`], which never holds a session up.

mod links;
mod outbox;
pub(crate) mod pick;
mod prompt;
mod review;
mod store;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use halterio_doc::{
    MessagePart, MessageRole, MessageStatus, SessionCommandPayload, SessionMessageEntry,
};
use halterio_proto::bot_tasks::{
    BotEventKind, BotTask, BotTaskEvent, BotTaskSettings, BotTaskSettingsStatus, DeliverVerdict,
    TASKS_OFF, TaskKind,
};
use halterio_proto::secret_requests::SecretRequest;
use halterio_proto::{
    AuthState, ChatConfig, DoneStatus, HarnessId, RunRequest, SandboxLevel, Session, SessionStatus,
    ToolCall, UserInputAnswer, UserInputQuestion, WorkspaceScope, WorktreeSpec,
};
use tokio::sync::watch;

use crate::{
    CheckoutDiffSync, DocHost, EngineError, HarnessRegistry, Repos, SessionsEngine, WorkspaceHost,
};
use outbox::Outbox;
use pick::{Candidate, Pick};
use store::{Conversation, Pending, Phase, State, Store, TaskRecord};

/// How often running tasks are looked at, besides every session change.
const TICK: Duration = Duration::from_secs(2);
/// `progress` at most this often.
const PROGRESS_EVERY: chrono::Duration = chrono::Duration::seconds(60);
const MAX_PROGRESS_CHARS: usize = 600;
const PENDING_TIMEOUT: Duration = Duration::from_secs(20);
/// The confirmation card's answers.
const RUN: &str = "Run";
const DECLINE: &str = "Decline";
const CONFIRM_PREFIX: &str = "bot-confirm-";

/// Open confirmation cards: request id → the service that waits on it.
static CONFIRMS: LazyLock<Mutex<HashMap<String, Weak<Inner>>>> = LazyLock::new(Default::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

/// Whether `harness` keeps a level when nobody watches (automations'
/// `unattended_check`): a task brings outside text, so it runs only on an
/// agent that enforces its sandbox.
fn enforces_sandbox(harness: HarnessId) -> bool {
    matches!(
        harness,
        HarnessId::ClaudeCode | HarnessId::Codex | HarnessId::Mock
    )
}

fn agent_name(harness: HarnessId) -> String {
    match harness {
        HarnessId::ClaudeCode => "Claude Code".into(),
        HarnessId::Codex => "Codex".into(),
        other => {
            let raw = serde_json::to_value(other)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let mut chars = raw.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => "This agent".into(),
            }
        }
    }
}

/// Builds a chat's session link (`links::conversation_link`).
type LinkMaker = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What reaches the edge for pending tasks: its URL and the account bearer.
#[derive(Clone)]
struct EdgeAccess {
    url: String,
    token: Arc<dyn halterio_rpc::TokenSource>,
}

/// What the service needs from the engine.
pub struct BotTasksDeps {
    pub data_dir: PathBuf,
    pub store_root: PathBuf,
    pub workspace: WorkspaceHost,
    pub doc_host: DocHost,
    pub sessions: SessionsEngine,
    pub repos: Repos,
    pub diff_sync: CheckoutDiffSync,
    pub registry: Arc<HarnessRegistry>,
    pub device_id: String,
    pub device_name: String,
    /// A Cloud computer takes tasks unless the person turns them off.
    pub cloud_computer: bool,
}

#[derive(Clone)]
pub struct BotTasks {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    data_dir: PathBuf,
    cloud_computer: bool,
    workspace: WorkspaceHost,
    doc_host: DocHost,
    sessions: SessionsEngine,
    repos: Repos,
    diff_sync: CheckoutDiffSync,
    registry: Arc<HarnessRegistry>,
    device_id: String,
    device_name: String,
    settings: Mutex<BotTaskSettings>,
    state: Mutex<State>,
    outbox: Outbox,
    http: reqwest::Client,
    link: Mutex<Option<LinkMaker>>,
    secrets: Mutex<Option<watch::Receiver<Vec<SecretRequest>>>>,
    edge: Mutex<Option<EdgeAccess>>,
    /// One task handled at a time (a follow-up waits for its first task).
    work: tokio::sync::Mutex<()>,
    /// Tasks whose publishing or review step is running ([`review`]).
    moving: Mutex<HashSet<String>>,
    /// One pending fetch at a time; a check asked for during one runs after.
    fetch: tokio::sync::Mutex<()>,
    fetch_again: AtomicBool,
    started: AtomicBool,
}

impl BotTasks {
    pub fn open(deps: BotTasksDeps) -> Self {
        let store = Store::new(&deps.data_dir, &deps.store_root);
        let settings = store.load_settings(deps.cloud_computer);
        let mut state = store.load_state();
        state.prune(Utc::now());
        let inner = Arc::new(Inner {
            store,
            data_dir: deps.data_dir,
            cloud_computer: deps.cloud_computer,
            workspace: deps.workspace,
            doc_host: deps.doc_host,
            sessions: deps.sessions,
            repos: deps.repos,
            diff_sync: deps.diff_sync,
            registry: deps.registry,
            device_id: deps.device_id,
            device_name: deps.device_name,
            settings: Mutex::new(settings),
            state: Mutex::new(state),
            outbox: Outbox::new(),
            http: reqwest::Client::builder()
                .timeout(PENDING_TIMEOUT)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            link: Mutex::new(None),
            secrets: Mutex::new(None),
            edge: Mutex::new(None),
            work: tokio::sync::Mutex::new(()),
            moving: Mutex::new(HashSet::new()),
            fetch: tokio::sync::Mutex::new(()),
            fetch_again: AtomicBool::new(false),
            started: AtomicBool::new(false),
        });
        // Cards an earlier run of the engine left open still take answers.
        for conversation in lock(&inner.state).conversations.values() {
            if let Some(id) = conversation
                .pending
                .as_ref()
                .and_then(|p| p.confirm_request.clone())
            {
                lock(&CONFIRMS).insert(id, Arc::downgrade(&inner));
            }
        }
        Self { inner }
    }

    /// Whether this computer is a Cloud computer (it has the vault identity
    /// the edge enrolled it with).
    pub fn is_cloud_computer(data_dir: &Path) -> bool {
        data_dir.join(crate::computer_vault::VAULT_FILE).is_file()
    }

    // ---- settings -------------------------------------------------------

    pub fn settings(&self) -> BotTaskSettingsStatus {
        BotTaskSettingsStatus {
            settings: lock(&self.inner.settings).clone(),
            cloud_computer: self.inner.cloud_computer,
            default_agent: self.inner.doc_host.default_harness(),
        }
    }

    pub fn set_settings(
        &self,
        settings: BotTaskSettings,
    ) -> Result<BotTaskSettingsStatus, EngineError> {
        if settings.sandbox == SandboxLevel::DangerFullAccess {
            return Err(other(
                "Tasks can’t run with Full access: a task brings text from Linear or GitHub. \
                 Pick Can edit or Read only.",
            ));
        }
        let agent = settings
            .agent
            .unwrap_or_else(|| self.inner.doc_host.default_harness());
        if !enforces_sandbox(agent) {
            return Err(other(format!(
                "{} doesn’t enforce a sandbox, so it can’t take tasks. Pick Claude Code or Codex.",
                agent_name(agent)
            )));
        }
        let mut settings = settings;
        settings.model = settings
            .model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        self.inner.store.save_settings(&settings)?;
        *lock(&self.inner.settings) = settings;
        Ok(self.settings())
    }

    // ---- wiring ---------------------------------------------------------

    /// How session links are made: `scope` and the sign-in name the
    /// workspace the app opens them in.
    pub fn set_session_links(
        &self,
        scope: WorkspaceScope,
        auth: Arc<dyn Fn() -> AuthState + Send + Sync>,
    ) {
        let device_id = self.inner.device_id.clone();
        let maker: LinkMaker = Arc::new(move |chat_id: &str| {
            links::workspace_locator(scope, &auth(), &device_id)
                .map(|locator| links::conversation_link(chat_id, &locator))
        });
        *lock(&self.inner.link) = Some(maker);
    }

    /// Open secret requests, so a task says when the agent asked for one.
    pub fn set_secret_requests(&self, requests: watch::Receiver<Vec<SecretRequest>>) {
        *lock(&self.inner.secrets) = Some(requests);
    }

    /// The edge this computer is signed in to, for its pending tasks.
    pub fn set_edge(&self, url: &str, token: Arc<dyn halterio_rpc::TokenSource>) {
        *lock(&self.inner.edge) = Some(EdgeAccess {
            url: url.trim_end_matches('/').to_string(),
            token,
        });
    }

    /// Watch the sessions tasks run in, and handle tasks an earlier run of
    /// the engine took but didn't get to. Once.
    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let mut rows = self.inner.sessions.watch_sessions();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = rows.changed() => if changed.is_err() { return },
                    _ = tokio::time::sleep(TICK) => {}
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let rows = rows.borrow_and_update().clone();
                Inner::tick(&inner, &rows).await;
            }
        });
        let waiting: Vec<String> = lock(&self.inner.state)
            .tasks
            .values()
            .filter(|t| t.phase == Phase::Received)
            .map(|t| t.task_id.clone())
            .collect();
        for task_id in waiting {
            let inner = self.inner.clone();
            tokio::spawn(async move { Inner::handle(&inner, &task_id).await });
        }
    }

    // ---- delivery -------------------------------------------------------

    /// Take `task` (§11.3). The work happens after the answer: a refusal is
    /// final, and anything else that goes wrong is a `failed` event.
    pub async fn deliver(&self, task: BotTask) -> DeliverVerdict {
        let verdict = self.inner.take(task);
        if let (DeliverVerdict::Accepted, Some(task_id)) = verdict {
            let inner = self.inner.clone();
            tokio::spawn(async move { Inner::handle(&inner, &task_id).await });
            return DeliverVerdict::Accepted;
        }
        verdict.0
    }

    /// Whether a task isn't over yet in `chat_id`'s session: it waits for
    /// approval, its turn runs, or its review comes back there.
    pub fn at_work_in(&self, chat_id: &str) -> bool {
        lock(&self.inner.state)
            .tasks
            .values()
            .any(|task| task.chat_id.as_deref() == Some(chat_id) && task.phase != Phase::Ended)
    }

    /// Ask the edge for tasks waiting for this computer, in the background.
    pub fn check_pending_soon(&self) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            if let Err(error) = this.check_pending().await {
                tracing::info!(%error, "bot tasks: couldn’t check for tasks");
            }
        });
    }

    /// `GET {edge}/bot/tasks/pending?device=<id>`, then each task to
    /// [`Self::deliver`] and `POST /bot/tasks/{id}/ack` with its verdict.
    /// The number of tasks handed over.
    pub async fn check_pending(&self) -> Result<usize, EngineError> {
        let inner = &self.inner;
        inner.fetch_again.store(true, Ordering::SeqCst);
        let _one = inner.fetch.lock().await;
        let mut handed = 0;
        // A check asked for while one ran runs once more after it.
        while inner.fetch_again.swap(false, Ordering::SeqCst) {
            handed += self.fetch_once().await?;
        }
        Ok(handed)
    }

    async fn fetch_once(&self) -> Result<usize, EngineError> {
        let Some(edge) = lock(&self.inner.edge).clone() else {
            return Ok(0);
        };
        let bearer = edge
            .token
            .token()
            .await
            .map_err(|e| other(format!("no sign-in for the edge: {e}")))?;
        let url = format!(
            "{}/bot/tasks/pending?device={}",
            edge.url,
            encode(&self.inner.device_id)
        );
        let response = self
            .inner
            .http
            .get(&url)
            .bearer_auth(&bearer)
            .send()
            .await
            .map_err(|e| other(format!("pending tasks: {}", e.without_url())))?;
        let status = response.status();
        // An edge without the bot (older, or the intake off) has no route.
        if status.as_u16() == 404 {
            return Ok(0);
        }
        if !status.is_success() {
            return Err(other(format!("pending tasks: the edge answered {status}")));
        }
        let listing: serde_json::Value = response
            .json()
            .await
            .map_err(|e| other(format!("pending tasks: {}", e.without_url())))?;
        let tasks = listing["tasks"].as_array().cloned().unwrap_or_default();
        let mut handed = 0;
        for raw in tasks {
            let task_id = raw["taskId"].as_str().unwrap_or_default().to_string();
            let token = raw["reply"]["token"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let verdict = match serde_json::from_value::<BotTask>(raw) {
                Ok(task) => self.deliver(task).await,
                Err(_) => DeliverVerdict::refused("the task isn’t valid"),
            };
            if !halterio_proto::bot_tasks::valid_task_id(&task_id) || token.is_empty() {
                tracing::warn!("bot tasks: a pending task without an id or token; not acked");
                continue;
            }
            handed += 1;
            let ack = self
                .inner
                .http
                .post(format!("{}/bot/tasks/{task_id}/ack", edge.url))
                .bearer_auth(&token)
                .json(&serde_json::json!({
                    "token": token,
                    "verdict": verdict.line(),
                    "device": self.inner.device_id,
                }))
                .send()
                .await;
            match ack {
                Ok(r) if r.status().is_success() => {}
                Ok(r) => tracing::warn!(task = %task_id, status = r.status().as_u16(),
                    "bot tasks: the ack wasn’t taken"),
                Err(e) => tracing::warn!(task = %task_id, error = %e.without_url(),
                    "bot tasks: the ack didn’t go out"),
            }
        }
        Ok(handed)
    }
}

/// The confirmation card `request_id` in `chat_id` was answered. `false`
/// when it isn't one of ours (the doc host then answers it as usual).
pub(crate) fn answer_confirm(chat_id: &str, request_id: &str, answers: &[UserInputAnswer]) -> bool {
    if !request_id.starts_with(CONFIRM_PREFIX) {
        return false;
    }
    let Some(inner) = lock(&CONFIRMS).get(request_id).and_then(Weak::upgrade) else {
        return false;
    };
    let run = answers
        .iter()
        .flat_map(|a| a.labels.iter())
        .any(|label| label.trim().eq_ignore_ascii_case(RUN));
    lock(&CONFIRMS).remove(request_id);
    let request_id = request_id.to_string();
    let chat_id = chat_id.to_string();
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::spawn(async move { Inner::confirmed(&inner, &chat_id, &request_id, run).await });
    }
    true
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `text`, cut to `max` characters.
fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

impl Inner {
    fn save(&self, state: &State) {
        if let Err(error) = self.store.save_state(state) {
            tracing::warn!(%error, "bot tasks: couldn’t save");
        }
    }

    /// Check and record a task. `Some(task id)` with `Accepted`.
    fn take(&self, task: BotTask) -> (DeliverVerdict, Option<String>) {
        if let Some(problem) = task.problem() {
            return (DeliverVerdict::refused(problem), None);
        }
        let settings = lock(&self.settings).clone();
        if !settings.enabled {
            return (DeliverVerdict::refused(TASKS_OFF), None);
        }
        let agent = settings
            .agent
            .unwrap_or_else(|| self.doc_host.default_harness());
        if !enforces_sandbox(agent) {
            return (
                DeliverVerdict::refused(format!(
                    "{} doesn’t enforce a sandbox on this computer; pick Claude Code or Codex in its Tasks settings",
                    agent_name(agent)
                )),
                None,
            );
        }
        let mut state = lock(&self.state);
        if state.tasks.contains_key(&task.task_id) {
            return (DeliverVerdict::AlreadyReceived, None);
        }
        let task_id = task.task_id.clone();
        tracing::info!(task = %task_id, source = %task.source, kind = ?task.kind, "bot task taken");
        state.tasks.insert(
            task_id.clone(),
            TaskRecord {
                task_id: task_id.clone(),
                conversation: task.conversation.clone(),
                received_at: Utc::now(),
                reply: task.reply.clone(),
                seq: 0,
                phase: Phase::Received,
                task: Some(task),
                chat_id: None,
                turns_to_wait: 0,
                baseline_turn: None,
                after: None,
                last_progress_at: None,
                last_progress: None,
                asked: Vec::new(),
                summary: None,
                pull_request: None,
                review_chat: None,
                review_since: None,
                fix_rounds: 0,
                ended_at: None,
            },
        );
        self.save(&state);
        (DeliverVerdict::Accepted, Some(task_id))
    }

    /// Post an event for `task_id`. A task that ended sends nothing more.
    fn emit(
        &self,
        task_id: &str,
        kind: BotEventKind,
        text: impl Into<String>,
        chat_id: Option<&str>,
        pull_request_url: Option<String>,
    ) {
        let link = lock(&self.link).clone();
        let mut state = lock(&self.state);
        let Some(record) = state.tasks.get_mut(task_id) else {
            return;
        };
        if record.phase == Phase::Ended {
            return;
        }
        record.seq += 1;
        let event = BotTaskEvent {
            seq: record.seq,
            kind,
            text: text.into(),
            chat_id: chat_id.map(str::to_string),
            session_url: chat_id.and_then(|chat| link.as_ref().and_then(|make| make(chat))),
            pull_request_url,
        };
        if kind.is_final() {
            record.phase = Phase::Ended;
            record.ended_at = Some(Utc::now());
            record.task = None;
        }
        let (url, token) = (record.reply.url.clone(), record.reply.token.clone());
        self.save(&state);
        drop(state);
        tracing::info!(task = %task_id, seq = event.seq, kind = ?kind, "bot task event");
        self.outbox.send(task_id, &url, &token, event);
    }

    fn set_phase(&self, task_id: &str, phase: Phase) {
        let mut state = lock(&self.state);
        if let Some(record) = state.tasks.get_mut(task_id) {
            record.phase = phase;
            if phase != Phase::Received {
                record.task = None;
            }
        }
        self.save(&state);
    }

    // ---- handling ---------------------------------------------------------

    async fn handle(this: &Arc<Inner>, task_id: &str) {
        let _one = this.work.lock().await;
        let task = {
            let state = lock(&this.state);
            match state.tasks.get(task_id) {
                Some(record) if record.phase == Phase::Received => record.task.clone(),
                _ => None,
            }
        };
        let Some(task) = task else {
            return;
        };
        if let Err(error) = Self::handle_task(this, task).await {
            tracing::warn!(task = %task_id, %error, "bot task failed");
            this.emit(task_id, BotEventKind::Failed, error, None, None);
        }
    }

    async fn handle_task(this: &Arc<Inner>, task: BotTask) -> Result<(), String> {
        let task_id = task.task_id.clone();
        let conversation = lock(&this.state)
            .conversations
            .get(&task.conversation)
            .cloned();
        // The newest task of a conversation gets its events.
        let mut unfinished = None;
        {
            let mut state = lock(&this.state);
            let now = Utc::now();
            let entry = state
                .conversations
                .entry(task.conversation.clone())
                .or_insert_with(|| Conversation {
                    task_id: task_id.clone(),
                    chat_id: None,
                    pending: None,
                    base: None,
                    footer: None,
                    updated_at: now,
                });
            let earlier = std::mem::replace(&mut entry.task_id, task_id.clone());
            entry.updated_at = now;
            // A task that only asked (which project, or Run?) hands the
            // conversation over: its answer reports on the newer task.
            if earlier != task_id
                && let Some(record) = state.tasks.get_mut(&earlier)
            {
                match record.phase {
                    Phase::Asking | Phase::Confirming => {
                        record.phase = Phase::Ended;
                        record.ended_at = Some(now);
                        record.task = None;
                    }
                    Phase::Publishing | Phase::Reviewing => unfinished = Some(record.clone()),
                    _ => {}
                }
            }
            this.save(&state);
        }
        if let Some(earlier) = unfinished {
            this.hand_over(&earlier).await;
        }
        let follow_up = task.kind == TaskKind::FollowUp;
        if let Some(conversation) = conversation.filter(|_| follow_up) {
            if let Some(pending) = conversation.pending.clone() {
                if pending.confirm_request.is_some() {
                    this.set_phase(&task_id, Phase::Confirming);
                    this.emit(
                        &task_id,
                        BotEventKind::Progress,
                        format!(
                            "It still waits for your approval in Halterio on {}.",
                            this.device_name
                        ),
                        conversation.chat_id.as_deref(),
                        None,
                    );
                    return Ok(());
                }
                // The answer to "which project?".
                let candidates = this.candidates().await;
                return match pick::answer(&task.request, &pending.choices, &candidates) {
                    Pick::Sure(project) => {
                        Self::begin(this, &task_id, &project, pending.task).await
                    }
                    Pick::Unsure(choices) => {
                        this.ask_project(&task_id, pending.task, choices, &candidates);
                        Ok(())
                    }
                };
            }
            if let Some(chat_id) = conversation.chat_id.as_deref()
                && this.workspace.chat(chat_id).ok().flatten().is_some()
            {
                return this.follow_up(&task_id, &task, chat_id);
            }
        }
        let candidates = this.candidates().await;
        match pick::pick(
            task.repository.as_ref().map(|r| r.full_name.as_str()),
            &task.hints,
            &task.request,
            &candidates,
        ) {
            Pick::Sure(project) => Self::begin(this, &task_id, &project, task).await,
            Pick::Unsure(choices) => {
                this.ask_project(&task_id, task, choices, &candidates);
                Ok(())
            }
        }
    }

    /// This computer's projects, most recently used first.
    async fn candidates(&self) -> Vec<Candidate> {
        let spaces: Vec<halterio_proto::Space> = self
            .workspace
            .read_spaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| s.device_id == self.device_id)
            .collect();
        let mut used: HashMap<String, DateTime<Utc>> = HashMap::new();
        for chat in self.workspace.read_chats().unwrap_or_default() {
            let Some(space) = chat.space_id.clone() else {
                continue;
            };
            let at = chat.last_message_at.unwrap_or(chat.created_at);
            let slot = used.entry(space).or_insert(at);
            if at > *slot {
                *slot = at;
            }
        }
        let mut out = Vec::new();
        for space in spaces {
            let repo = match &space.github_repo {
                Some(repo) => Some(repo.clone()),
                None if space.git_detected || Path::new(&space.path).join(".git").exists() => {
                    self.repos.github_repo(Path::new(&space.path)).await
                }
                None => None,
            };
            let last = used.get(&space.id).copied().unwrap_or(space.created_at);
            out.push((
                last,
                Candidate {
                    id: space.id.clone(),
                    name: space.display_name().to_string(),
                    repo,
                },
            ));
        }
        out.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        out.into_iter().map(|(_, c)| c).collect()
    }

    /// "Which project?" (§11.4): the conversation keeps the task until the
    /// answer comes.
    fn ask_project(&self, task_id: &str, task: BotTask, choices: Vec<String>, all: &[Candidate]) {
        if choices.is_empty() {
            self.emit(
                task_id,
                BotEventKind::Failed,
                format!(
                    "There are no projects on {}. Add one in Halterio, then ask again.",
                    self.device_name
                ),
                None,
                None,
            );
            return;
        }
        let lines: Vec<String> = choices
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                all.iter()
                    .find(|c| &c.id == id)
                    .map(|c| format!("{}. {}", i + 1, c.label()))
            })
            .collect();
        let text = format!(
            "Which project on {} is this for? Reply with its number or name:\n{}",
            self.device_name,
            lines.join("\n")
        );
        {
            let mut state = lock(&self.state);
            if let Some(conversation) = state.conversations.get_mut(&task.conversation) {
                conversation.pending = Some(Pending {
                    task,
                    choices,
                    project_id: None,
                    confirm_request: None,
                });
                conversation.task_id = task_id.to_string();
                conversation.updated_at = Utc::now();
            }
            if let Some(record) = state.tasks.get_mut(task_id) {
                record.phase = Phase::Asking;
                record.task = None;
            }
            self.save(&state);
        }
        self.emit(task_id, BotEventKind::Question, text, None, None);
    }

    /// The project is known: confirm first, or start the session.
    async fn begin(
        this: &Arc<Inner>,
        task_id: &str,
        project_id: &str,
        task: BotTask,
    ) -> Result<(), String> {
        let space = this
            .workspace
            .space(project_id)
            .ok()
            .flatten()
            .ok_or("The project is gone from this computer")?;
        if !this.repos.is_repo(Path::new(&space.path)).await {
            return Err(format!(
                "{} isn’t a git repository, so a task can’t get a worktree there.",
                space.display_name()
            ));
        }
        let chat_id = uuid::Uuid::new_v4().to_string();
        this.create_chat(&chat_id, &space, &prompt::title(&task))?;
        if lock(&this.settings).confirm_first {
            return this.ask_to_confirm(this, task_id, &chat_id, &space, task);
        }
        this.run(task_id, &chat_id, &space, &task).await
    }

    fn chat_config(&self) -> (ChatConfig, bool) {
        let settings = lock(&self.settings).clone();
        (
            ChatConfig {
                account: None,
                harness: settings
                    .agent
                    .unwrap_or_else(|| self.doc_host.default_harness()),
                model: settings.model.clone(),
                reasoning: None,
                model_options: Default::default(),
                sandbox: settings.sandbox,
            },
            settings.auto_approve,
        )
    }

    fn create_chat(
        &self,
        chat_id: &str,
        space: &halterio_proto::Space,
        title: &str,
    ) -> Result<(), String> {
        let (config, _) = self.chat_config();
        self.workspace
            .create_chat_with_parent(chat_id, Some(&space.id), None, Some(config), None, None)
            .map_err(|e| format!("Couldn’t start a session: {e}"))?;
        if let Err(error) = self.workspace.rename_chat(chat_id, title) {
            tracing::warn!(chat = %chat_id, %error, "bot task: couldn’t title the session");
        }
        Ok(())
    }

    /// The question card agents ask with: Run or Decline.
    fn ask_to_confirm(
        &self,
        this: &Arc<Inner>,
        task_id: &str,
        chat_id: &str,
        space: &halterio_proto::Space,
        task: BotTask,
    ) -> Result<(), String> {
        let request_id = format!("{CONFIRM_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let source = prompt::source_name(&task.source);
        let who = if task.sender.name.trim().is_empty() {
            "Someone".to_string()
        } else {
            task.sender.name.trim().to_string()
        };
        let question = format!(
            "{who} asked from {source}: “{}”. Run it in {} on this computer?",
            cut(&task.request, 400),
            space.display_name()
        );
        let entry = SessionMessageEntry {
            id: format!("bot-confirm:{}", uuid::Uuid::new_v4()),
            role: MessageRole::Assistant,
            parts: vec![MessagePart::Input {
                id: format!("in-{request_id}"),
                request_id: request_id.clone(),
                questions: vec![UserInputQuestion {
                    id: "confirm".into(),
                    header: format!("Task from {source}"),
                    question,
                    options: vec![RUN.into(), DECLINE.into()],
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    option_details: Vec::new(),
                }],
                resolved: false,
            }],
            created_at: Utc::now().timestamp_millis(),
            device_id: self.device_id.clone(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        };
        let handle = self
            .doc_host
            .open(chat_id)
            .map_err(|e| format!("Couldn’t ask for approval: {e}"))?;
        handle
            .doc()
            .push_message(&entry)
            .map_err(|e| format!("Couldn’t ask for approval: {e}"))?;
        if let Err(error) = self.doc_host.persist_fork(&handle) {
            tracing::warn!(chat = %chat_id, %error, "bot task: couldn’t save the approval card");
        }
        lock(&CONFIRMS).insert(request_id.clone(), Arc::downgrade(this));
        {
            let mut state = lock(&self.state);
            if let Some(conversation) = state.conversations.get_mut(&task.conversation) {
                conversation.chat_id = Some(chat_id.to_string());
                conversation.pending = Some(Pending {
                    task,
                    choices: Vec::new(),
                    project_id: Some(space.id.clone()),
                    confirm_request: Some(request_id),
                });
                conversation.task_id = task_id.to_string();
                conversation.updated_at = Utc::now();
            }
            if let Some(record) = state.tasks.get_mut(task_id) {
                record.phase = Phase::Confirming;
                record.chat_id = Some(chat_id.to_string());
                record.task = None;
            }
            self.save(&state);
        }
        crate::notify_hook::post(
            &self.data_dir,
            crate::notify_hook::Kind::Request,
            "A task waits for your approval",
            &self.pending_title(chat_id),
            Some(chat_id),
        );
        self.emit(
            task_id,
            BotEventKind::Progress,
            format!("Waiting for approval in Halterio on {}.", self.device_name),
            Some(chat_id),
            None,
        );
        Ok(())
    }

    fn pending_title(&self, chat_id: &str) -> String {
        self.workspace
            .chat(chat_id)
            .ok()
            .flatten()
            .and_then(|c| c.title)
            .unwrap_or_default()
    }

    /// The card was answered.
    async fn confirmed(this: &Arc<Inner>, chat_id: &str, request_id: &str, run: bool) {
        let _one = this.work.lock().await;
        let found = {
            let state = lock(&this.state);
            state.conversations.iter().find_map(|(key, c)| {
                c.pending
                    .as_ref()
                    .filter(|p| p.confirm_request.as_deref() == Some(request_id))
                    .map(|p| (key.clone(), c.task_id.clone(), p.clone()))
            })
        };
        let Some((key, task_id, pending)) = found else {
            return;
        };
        {
            let mut state = lock(&this.state);
            if let Some(conversation) = state.conversations.get_mut(&key) {
                conversation.pending = None;
            }
            this.save(&state);
        }
        if !run {
            this.emit(
                &task_id,
                BotEventKind::Failed,
                "Declined",
                Some(chat_id),
                None,
            );
            return;
        }
        let space = pending
            .project_id
            .as_deref()
            .and_then(|id| this.workspace.space(id).ok().flatten());
        let result = match space {
            Some(space) => this.run(&task_id, chat_id, &space, &pending.task).await,
            None => Err("The project is gone from this computer".into()),
        };
        if let Err(error) = result {
            this.emit(&task_id, BotEventKind::Failed, error, Some(chat_id), None);
        }
    }

    /// The session's first run, in a fresh worktree of the project.
    async fn run(
        &self,
        task_id: &str,
        chat_id: &str,
        space: &halterio_proto::Space,
        task: &BotTask,
    ) -> Result<(), String> {
        let (config, auto_approve) = self.chat_config();
        let repo = space.path.clone();
        let base = crate::commit_checkout::publish::task_base(&self.registry, Path::new(&repo))
            .await
            .ok_or("The project has no commit to start from")?;
        // Every turn in the session stays at the preset's level (AG-9).
        if config.sandbox != SandboxLevel::DangerFullAccess {
            self.sessions.enforcement().hold(chat_id, config.sandbox);
        }
        let request = RunRequest {
            account: None,
            prompt: prompt::message(task, false),
            harness: Some(config.harness),
            model: config.model.clone(),
            reasoning: None,
            model_options: Default::default(),
            cwd: repo.clone(),
            sandbox: config.sandbox,
            auto_approve,
            resume: None,
            attachments: Vec::new(),
            worktree: Some(WorktreeSpec {
                repo_path: repo,
                base: base.clone(),
                space_id: Some(space.id.clone()),
            }),
            mcp: None,
            env: Default::default(),
        };
        self.doc_host
            .queue_command(
                chat_id,
                SessionCommandPayload::Run {
                    request,
                    message_id: uuid::Uuid::new_v4().to_string(),
                },
            )
            .map_err(|e| format!("Couldn’t start the session: {e}"))?;
        {
            let mut state = lock(&self.state);
            if let Some(c) = state.conversations.get_mut(&task.conversation) {
                c.base = Some(base);
                c.footer = prompt::footer(task);
            }
            self.save(&state);
        }
        self.running(task_id, &task.conversation, chat_id, 0, None);
        self.emit(
            task_id,
            BotEventKind::Started,
            format!(
                "Started a session in {} on {}.",
                space.display_name(),
                self.device_name
            ),
            Some(chat_id),
            None,
        );
        Ok(())
    }

    /// Mark `task_id` as the one `chat_id`'s next turn reports to.
    fn running(
        &self,
        task_id: &str,
        conversation: &str,
        chat_id: &str,
        turns_to_wait: u32,
        baseline: Option<String>,
    ) {
        let mut state = lock(&self.state);
        if let Some(c) = state.conversations.get_mut(conversation) {
            c.chat_id = Some(chat_id.to_string());
            c.pending = None;
            c.task_id = task_id.to_string();
            c.updated_at = Utc::now();
        }
        if let Some(record) = state.tasks.get_mut(task_id) {
            record.phase = Phase::Running;
            record.chat_id = Some(chat_id.to_string());
            record.task = None;
            record.turns_to_wait = turns_to_wait;
            record.after = Some(Utc::now());
            // The turn this task waits for completes after `baseline`.
            record.baseline_turn = baseline;
            record.last_progress = None;
            record.last_progress_at = None;
            record.asked.clear();
        }
        self.save(&state);
    }

    /// A follow-up: the person's next message in the conversation's session.
    fn follow_up(&self, task_id: &str, task: &BotTask, chat_id: &str) -> Result<(), String> {
        let session = self.session(chat_id);
        let baseline = session.as_ref().and_then(|s| s.last_completed_turn.clone());
        let in_flight = self.sessions.turn_in_flight(chat_id);
        let open_question = if in_flight {
            self.open_questions(chat_id)
                .into_iter()
                .find(|(id, _)| !id.starts_with(CONFIRM_PREFIX))
        } else {
            None
        };
        let turns_to_wait = if let Some((request_id, questions)) = open_question {
            // The agent asked: the reply is the answer, and the turn goes on.
            let answers = questions
                .iter()
                .map(|q| UserInputAnswer {
                    question_id: q.id.clone(),
                    labels: vec![task.request.trim().to_string()],
                })
                .collect();
            self.doc_host
                .queue_command(
                    chat_id,
                    SessionCommandPayload::RespondInput {
                        request_id,
                        answers,
                    },
                )
                .map_err(|e| format!("Couldn’t answer the agent: {e}"))?;
            0
        } else {
            self.doc_host
                .queue_message_with_behavior(
                    chat_id,
                    &prompt::message(task, true),
                    Vec::new(),
                    true,
                )
                .map_err(|e| format!("Couldn’t send it to the session: {e}"))?;
            u32::from(in_flight)
        };
        self.running(
            task_id,
            &task.conversation,
            chat_id,
            turns_to_wait,
            baseline,
        );
        self.emit(
            task_id,
            BotEventKind::Started,
            format!("Sent to the session on {}.", self.device_name),
            Some(chat_id),
            None,
        );
        Ok(())
    }

    fn session(&self, chat_id: &str) -> Option<Session> {
        self.sessions
            .watch_sessions()
            .borrow()
            .iter()
            .find(|s| s.chat_id == chat_id)
            .cloned()
    }

    fn entries(&self, chat_id: &str) -> Vec<SessionMessageEntry> {
        self.doc_host
            .open(chat_id)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok())
            .unwrap_or_default()
    }

    /// Questions the agent asked that nobody answered yet.
    fn open_questions(&self, chat_id: &str) -> Vec<(String, Vec<UserInputQuestion>)> {
        let entries = self.entries(chat_id);
        let Some(last) = entries
            .iter()
            .rev()
            .find(|e| e.role == MessageRole::Assistant)
        else {
            return Vec::new();
        };
        last.parts
            .iter()
            .filter_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    questions,
                    resolved: false,
                    ..
                } => Some((request_id.clone(), questions.clone())),
                _ => None,
            })
            .collect()
    }

    // ---- watching sessions --------------------------------------------------

    async fn tick(this: &Arc<Inner>, rows: &[Session]) {
        Self::after_authors(this, rows);
        let running: Vec<(String, String)> = lock(&this.state)
            .tasks
            .values()
            .filter(|t| t.phase == Phase::Running)
            .filter_map(|t| t.chat_id.clone().map(|c| (t.task_id.clone(), c)))
            .collect();
        if running.is_empty() {
            return;
        }
        let secrets: Vec<SecretRequest> = lock(&this.secrets)
            .as_ref()
            .map(|rx| rx.borrow().clone())
            .unwrap_or_default();
        for (task_id, chat_id) in running {
            let session = rows.iter().find(|s| s.chat_id == chat_id);
            this.look(&task_id, &chat_id, session, &secrets);
        }
    }

    /// One running task: has its turn ended, does the agent ask something,
    /// is a progress line due?
    fn look(
        &self,
        task_id: &str,
        chat_id: &str,
        session: Option<&Session>,
        secrets: &[SecretRequest],
    ) {
        let Some(record) = lock(&self.state).tasks.get(task_id).cloned() else {
            return;
        };
        let Some(session) = session else {
            return;
        };
        let in_flight = matches!(
            session.status,
            SessionStatus::Working | SessionStatus::AwaitingInput
        );
        // A turn completed since this task's message went in. One the engine
        // closed after parking (a fast Claude turn) has only its outcome.
        let by_outcome = !in_flight
            && session.last_turn_outcome.as_ref().is_some_and(|outcome| {
                outcome.status == DoneStatus::Completed
                    && record.after.is_none_or(|after| outcome.finished_at > after)
            });
        if by_outcome
            || (session.last_completed_turn.is_some()
                && session.last_completed_turn != record.baseline_turn)
        {
            if record.turns_to_wait > 0 {
                let mut state = lock(&self.state);
                if let Some(r) = state.tasks.get_mut(task_id) {
                    r.turns_to_wait -= 1;
                    r.baseline_turn = session.last_completed_turn.clone();
                    r.after = Some(Utc::now());
                }
                self.save(&state);
                return;
            }
            // Ours, even when a later message already started the next turn.
            self.author_done(task_id, chat_id);
            return;
        }
        // A turn that ended another way.
        if !in_flight
            && let Some(outcome) = session.last_turn_outcome
            && record.after.is_none_or(|after| outcome.finished_at > after)
            && outcome.status != DoneStatus::Completed
            && outcome.limit.is_none()
            && !session.retry_pending()
        {
            if record.turns_to_wait > 0 {
                let mut state = lock(&self.state);
                if let Some(r) = state.tasks.get_mut(task_id) {
                    r.turns_to_wait -= 1;
                    r.after = Some(outcome.finished_at);
                }
                self.save(&state);
                return;
            }
            let text = match outcome.status {
                DoneStatus::Interrupted => "Stopped in Halterio.".to_string(),
                _ => self
                    .last_error(chat_id)
                    .map(|e| format!("The agent stopped with an error: {}", cut(&e, 500)))
                    .unwrap_or_else(|| "The agent stopped with an error.".into()),
            };
            self.emit(
                task_id,
                BotEventKind::Failed,
                text,
                Some(chat_id),
                self.pull_request(chat_id),
            );
            return;
        }
        if record.turns_to_wait > 0 {
            return;
        }
        // Questions: the agent's, and secret requests (never relayed).
        let mut asked = Vec::new();
        if session.status == SessionStatus::AwaitingInput {
            for (request_id, questions) in self.open_questions(chat_id) {
                if request_id.starts_with(CONFIRM_PREFIX) || record.asked.contains(&request_id) {
                    continue;
                }
                asked.push((request_id, question_text(&questions)));
            }
        }
        for secret in secrets.iter().filter(|s| s.chat_id == chat_id) {
            if record.asked.contains(&secret.id) {
                continue;
            }
            asked.push((
                secret.id.clone(),
                format!(
                    "The agent needs a secret: {}. Secrets aren’t sent here: open the session in Halterio to give it.",
                    cut(&secret.label, 120)
                ),
            ));
        }
        if !asked.is_empty() {
            {
                let mut state = lock(&self.state);
                if let Some(r) = state.tasks.get_mut(task_id) {
                    r.asked.extend(asked.iter().map(|(id, _)| id.clone()));
                }
                self.save(&state);
            }
            for (_, text) in asked {
                self.emit(task_id, BotEventKind::Question, text, Some(chat_id), None);
            }
            return;
        }
        // Progress, at most once a minute.
        let now = Utc::now();
        let since = record.last_progress_at.or(record.after).unwrap_or(now);
        if session.status == SessionStatus::Working && now - since >= PROGRESS_EVERY {
            let Some(text) = self.progress_text(chat_id) else {
                return;
            };
            if record.last_progress.as_deref() == Some(text.as_str()) {
                return;
            }
            {
                let mut state = lock(&self.state);
                if let Some(r) = state.tasks.get_mut(task_id) {
                    r.last_progress_at = Some(now);
                    r.last_progress = Some(text.clone());
                }
                self.save(&state);
            }
            self.emit(task_id, BotEventKind::Progress, text, Some(chat_id), None);
        }
    }

    /// The session's pull request, the newest it links.
    fn pull_request(&self, chat_id: &str) -> Option<String> {
        self.workspace
            .session_pull_requests()
            .into_iter()
            .filter(|pr| pr.session_id == chat_id && pr.is_visible())
            .max_by_key(|pr| pr.linked_at_ms)
            .map(|pr| pr.url)
    }

    fn last_error(&self, chat_id: &str) -> Option<String> {
        let entries = self.entries(chat_id);
        let last = entries
            .iter()
            .rev()
            .find(|e| e.role == MessageRole::Assistant)?;
        last.parts.iter().rev().find_map(|p| match p {
            MessagePart::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
    }

    /// The plan when the agent keeps one, else the step it is on: its
    /// latest words. Never tool output.
    fn progress_text(&self, chat_id: &str) -> Option<String> {
        let entries = self.entries(chat_id);
        let last = entries
            .iter()
            .rev()
            .find(|e| e.role == MessageRole::Assistant)?;
        let plan = last.parts.iter().rev().find_map(|p| match p {
            MessagePart::Tool {
                call: ToolCall::Todo { items },
                ..
            } if !items.is_empty() => Some(items.clone()),
            _ => None,
        });
        if let Some(items) = plan {
            let lines: Vec<String> = items
                .iter()
                .map(|item| {
                    let mark = match item.status() {
                        halterio_proto::TodoStatus::Completed => "☑",
                        halterio_proto::TodoStatus::InProgress => "▸",
                        _ => "☐",
                    };
                    format!("{mark} {}", cut(&item.text, 120))
                })
                .collect();
            return Some(cut(
                &format!("Plan:\n{}", lines.join("\n")),
                MAX_PROGRESS_CHARS,
            ));
        }
        let text = last.parts.iter().rev().find_map(|p| match p {
            MessagePart::Text { text, .. } if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        })?;
        let step = text
            .split("\n\n")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .last()?
            .to_string();
        Some(cut(&step, MAX_PROGRESS_CHARS))
    }
}

/// An agent's question, as the thread shows it.
fn question_text(questions: &[UserInputQuestion]) -> String {
    let mut out = Vec::new();
    for q in questions {
        let mut text = q.question.trim().to_string();
        if text.is_empty() {
            text = q.header.trim().to_string();
        }
        if !q.options.is_empty() {
            let options: Vec<String> = q
                .options
                .iter()
                .map(|o| format!("- {}", o.trim()))
                .collect();
            text.push('\n');
            text.push_str(&options.join("\n"));
        }
        out.push(text);
    }
    cut(&out.join("\n\n"), 2_000)
}
