//! Secret requests (docs/design/secret-requests.md): an agent asks the person
//! for a token, password, PIN or pairing code, and gets it without the value
//! entering the conversation.
//!
//! The agent's MCP server calls `RequestSecret` for its own chat and waits.
//! The person's card (any viewport that may drive the chat) answers with
//! `AnswerSecretRequest`, straight to this engine: the value never touches a
//! session doc, a journal, a `RunRequest`, a log line or the wire to the
//! edge. The agent receives one of:
//!
//! - a one-use **secret reference** (`secret-ref:<32 hex>`), held in this
//!   engine's memory only for [`REF_TTL`] and only for the chat that asked.
//!   A Halterio tool that takes one (an automation's tool settings) swaps it
//!   for the value inside the engine ([`SecretRequests::consume_ref`]);
//! - the path of an **owner-only file** under `{data_dir}/secret-requests`,
//!   for the agent's own commands (`"$(cat <file>)"`), deleted after
//!   [`FILE_TTL`]. The card tells the person the agent's commands can read it.
//!
//! Open requests live in memory: an engine restart closes them, and the
//! agent's call fails rather than waiting on a card nobody can answer. While
//! one is open its chat reads as awaiting input, so it moves into "Needs you"
//! and notifies like a question.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use tokio::sync::{oneshot, watch};
use zeroize::Zeroizing;

use halterio_proto::secret_requests::{
    SECRET_REF_PREFIX, SecretDelivery, SecretRequest, SecretRequestStatus, is_secret_ref,
};
use halterio_proto::{Session, SessionStatus};

use crate::EngineError;

/// How long a saved reference stays usable.
pub const REF_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a delivered file stays on disk.
pub const FILE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long the agent waits for an answer unless it asks otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const MIN_TIMEOUT: Duration = Duration::from_secs(1);
pub const MAX_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Open cards at once, over every chat.
const MAX_OPEN: usize = 16;
/// Unused references kept at once.
const MAX_REFS: usize = 256;
const MAX_VALUE_BYTES: usize = 16 * 1024;
const MAX_LABEL_CHARS: usize = 120;
const MAX_REASON_CHARS: usize = 1_000;
const FILES_DIR: &str = "secret-requests";
const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// What a request needs from the turn it runs in. [`crate::SessionsEngine`]
/// in the engine; a stub in tests.
pub trait ChatTurns: Send + Sync + 'static {
    fn sessions(&self) -> watch::Receiver<Vec<Session>>;
    /// Mark the chat awaiting the person (`true`) or working again (`false`).
    fn set_awaiting_user(&self, chat_id: &str, awaiting: bool);
}

impl ChatTurns for crate::SessionsEngine {
    fn sessions(&self) -> watch::Receiver<Vec<Session>> {
        self.watch_sessions()
    }

    fn set_awaiting_user(&self, chat_id: &str, awaiting: bool) {
        crate::SessionsEngine::set_awaiting_user(self, chat_id, awaiting);
    }
}

/// What the agent asked for.
#[derive(Debug, Clone)]
pub struct Ask {
    pub chat_id: String,
    pub label: String,
    pub reason: String,
    pub placeholder: Option<String>,
    pub delivery: SecretDelivery,
    pub timeout: Duration,
}

/// What the agent gets back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ref(String),
    File(PathBuf),
    Ended(SecretRequestStatus),
}

impl Outcome {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Outcome::Ref(secret_ref) => serde_json::json!({
                "status": SecretRequestStatus::Saved,
                "secretRef": secret_ref,
            }),
            Outcome::File(path) => serde_json::json!({
                "status": SecretRequestStatus::Saved,
                "file": path.to_string_lossy(),
            }),
            Outcome::Ended(status) => serde_json::json!({
                "status": status,
                "note": status.note(),
            }),
        }
    }
}

/// The person's answer to a card.
pub enum Answer {
    Save(Zeroizing<String>),
    Decline,
}

struct Open {
    request: SecretRequest,
    reply: oneshot::Sender<Outcome>,
}

struct StoredRef {
    chat_id: String,
    value: Zeroizing<String>,
    saved_at: Instant,
}

#[derive(Default)]
struct State {
    open: HashMap<String, Open>,
    refs: HashMap<String, StoredRef>,
}

struct Inner {
    files_dir: PathBuf,
    turns: Arc<dyn ChatTurns>,
    state: Mutex<State>,
    snapshot: watch::Sender<Vec<SecretRequest>>,
}

/// The engine's secret requests. Cheap to clone.
#[derive(Clone)]
pub struct SecretRequests {
    inner: Arc<Inner>,
}

impl SecretRequests {
    /// Files go under `{data_dir}/secret-requests`. Clears files older than
    /// [`FILE_TTL`] now, and every hour while a Tokio runtime runs.
    pub fn open(data_dir: &Path, turns: Arc<dyn ChatTurns>) -> Self {
        let this = Self {
            inner: Arc::new(Inner {
                files_dir: data_dir.join(FILES_DIR),
                turns,
                state: Mutex::new(State::default()),
                snapshot: watch::channel(Vec::new()).0,
            }),
        };
        this.sweep_files();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let weak = Arc::downgrade(&this.inner);
            runtime.spawn(async move {
                loop {
                    tokio::time::sleep(SWEEP_EVERY).await;
                    let Some(inner) = weak.upgrade() else { return };
                    let this = SecretRequests { inner };
                    this.sweep_files();
                    this.lock().prune_refs();
                }
            });
        }
        this
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every open card; a client filters by chat.
    pub fn watch(&self) -> watch::Receiver<Vec<SecretRequest>> {
        self.inner.snapshot.subscribe()
    }

    fn publish(&self) {
        let mut open: Vec<SecretRequest> = self
            .lock()
            .open
            .values()
            .map(|o| o.request.clone())
            .collect();
        open.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        self.inner.snapshot.send_if_modified(|current| {
            if *current == open {
                false
            } else {
                *current = open;
                true
            }
        });
    }

    /// Open a card and wait for the person, the timeout, or the end of the
    /// chat's turn. Dropping the future (the agent's call went away) closes
    /// the card.
    pub async fn request(&self, ask: Ask) -> Result<Outcome, EngineError> {
        let label = clip(ask.label.trim(), MAX_LABEL_CHARS);
        let reason = clip(ask.reason.trim(), MAX_REASON_CHARS);
        if label.is_empty() || reason.is_empty() {
            return Err(other("label and reason are required"));
        }
        if ask.chat_id.trim().is_empty() {
            return Err(other("request_secret works only for an agent in a chat"));
        }
        let placeholder = ask
            .placeholder
            .map(|p| clip(p.trim(), MAX_LABEL_CHARS))
            .filter(|p| !p.is_empty());
        let timeout = ask.timeout.clamp(MIN_TIMEOUT, MAX_TIMEOUT);
        let now = Utc::now();
        let request = SecretRequest {
            id: format!("sr_{}", uuid::Uuid::new_v4().simple()),
            chat_id: ask.chat_id.clone(),
            label,
            reason,
            placeholder,
            delivery: ask.delivery,
            created_at: now,
            expires_at: now + chrono::Duration::from_std(timeout).unwrap_or_default(),
        };
        let (reply, answered) = oneshot::channel();
        {
            let mut state = self.lock();
            if state.open.len() >= MAX_OPEN {
                return Err(other("Too many secret requests are open; wait for one to close"));
            }
            state.open.insert(
                request.id.clone(),
                Open {
                    request: request.clone(),
                    reply,
                },
            );
        }
        let _close = CloseOnDrop {
            requests: self.clone(),
            id: request.id.clone(),
            chat_id: request.chat_id.clone(),
        };
        self.publish();
        self.inner.turns.set_awaiting_user(&request.chat_id, true);
        let turn_ended = turn_ended(self.inner.turns.sessions(), &request.chat_id);
        let outcome = tokio::select! {
            answer = answered => answer.unwrap_or(Outcome::Ended(SecretRequestStatus::Cancelled)),
            () = tokio::time::sleep(timeout) => Outcome::Ended(SecretRequestStatus::TimedOut),
            () = turn_ended => Outcome::Ended(SecretRequestStatus::Cancelled),
        };
        Ok(outcome)
    }

    /// The person's answer. On `Save` the value becomes a reference or a
    /// file before the agent hears back; if the agent stopped waiting in the
    /// meantime, it is thrown away and this fails.
    pub fn answer(&self, chat_id: &str, request_id: &str, answer: Answer) -> Result<(), EngineError> {
        let open = {
            let mut state = self.lock();
            match state.open.get(request_id) {
                Some(open) if open.request.chat_id == chat_id => state.open.remove(request_id),
                _ => None,
            }
        };
        let Some(open) = open else {
            return Err(other("This secret request is no longer open"));
        };
        let outcome = match self.keep(&open.request, answer) {
            Ok(outcome) => outcome,
            Err(error) => {
                // Put the card back so the person can try again.
                self.lock().open.insert(open.request.id.clone(), open);
                return Err(error);
            }
        };
        self.publish();
        if let Err(undelivered) = open.reply.send(outcome) {
            self.discard(&undelivered);
            return Err(other("The agent stopped waiting, so this secret wasn't used"));
        }
        Ok(())
    }

    /// Turn an answer into what the agent receives.
    fn keep(&self, request: &SecretRequest, answer: Answer) -> Result<Outcome, EngineError> {
        let value = match answer {
            Answer::Decline => return Ok(Outcome::Ended(SecretRequestStatus::Declined)),
            Answer::Save(value) => normalize(value)?,
        };
        Ok(match request.delivery {
            SecretDelivery::SecretRef => Outcome::Ref(self.store_ref(&request.chat_id, value)?),
            SecretDelivery::File => Outcome::File(self.write_file(&value)?),
        })
    }

    fn store_ref(&self, chat_id: &str, value: Zeroizing<String>) -> Result<String, EngineError> {
        let mut state = self.lock();
        state.prune_refs();
        if state.refs.len() >= MAX_REFS {
            return Err(other("Too many unused secrets are waiting; try again later"));
        }
        let secret_ref = format!("{SECRET_REF_PREFIX}{}", uuid::Uuid::new_v4().simple());
        state.refs.insert(
            secret_ref.clone(),
            StoredRef {
                chat_id: chat_id.to_string(),
                value,
                saved_at: Instant::now(),
            },
        );
        Ok(secret_ref)
    }

    fn write_file(&self, value: &str) -> Result<PathBuf, EngineError> {
        let dir = &self.inner.files_dir;
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join(uuid::Uuid::new_v4().simple().to_string());
        crate::runner::write_private_atomic(&path, value.as_bytes())?;
        Ok(path)
    }

    fn discard(&self, outcome: &Outcome) {
        match outcome {
            Outcome::Ref(secret_ref) => {
                self.lock().refs.remove(secret_ref);
            }
            Outcome::File(path) => {
                let _ = std::fs::remove_file(path);
            }
            Outcome::Ended(_) => {}
        }
    }

    /// Whether `secret_ref` is live and was saved for `chat_id`.
    pub fn has_ref(&self, secret_ref: &str, chat_id: &str) -> bool {
        let mut state = self.lock();
        state.prune_refs();
        state
            .refs
            .get(secret_ref)
            .is_some_and(|stored| stored.chat_id == chat_id)
    }

    /// The value behind `secret_ref`, once: it is gone afterwards. Only the
    /// chat it was saved for may use it.
    pub fn consume_ref(
        &self,
        secret_ref: &str,
        chat_id: &str,
    ) -> Result<Zeroizing<String>, EngineError> {
        if !is_secret_ref(secret_ref) {
            return Err(other("That secretRef is not valid"));
        }
        let mut state = self.lock();
        state.prune_refs();
        match state.refs.get(secret_ref) {
            Some(stored) if stored.chat_id == chat_id => {}
            _ => {
                return Err(other(
                    "That secretRef was already used, expired, or belongs to another chat. \
                     Ask again with request_secret.",
                ));
            }
        }
        Ok(state
            .refs
            .remove(secret_ref)
            .map(|stored| stored.value)
            .unwrap_or_default())
    }

    /// Delete delivered files older than [`FILE_TTL`].
    fn sweep_files(&self) {
        let Ok(entries) = std::fs::read_dir(&self.inner.files_dir) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_none_or(|age| age > FILE_TTL);
            if old {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    fn close(&self, id: &str, chat_id: &str) {
        let still_open_for_chat = {
            let mut state = self.lock();
            state.open.remove(id);
            state.open.values().any(|o| o.request.chat_id == chat_id)
        };
        self.publish();
        if !still_open_for_chat {
            self.inner.turns.set_awaiting_user(chat_id, false);
        }
    }
}

impl State {
    fn prune_refs(&mut self) {
        self.refs.retain(|_, stored| stored.saved_at.elapsed() < REF_TTL);
    }
}

/// Closes a request's card however its wait ends, including when the
/// agent's call is dropped.
struct CloseOnDrop {
    requests: SecretRequests,
    id: String,
    chat_id: String,
}

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.requests.close(&self.id, &self.chat_id);
    }
}

/// Resolves once the chat's turn has run and then settled. A chat never
/// seen working (no status row yet) waits for the timeout instead.
async fn turn_ended(mut sessions: watch::Receiver<Vec<Session>>, chat_id: &str) {
    let mut seen_active = false;
    loop {
        let status = sessions
            .borrow_and_update()
            .iter()
            .find(|s| s.chat_id == chat_id)
            .map(|s| s.status);
        match status {
            Some(SessionStatus::Working | SessionStatus::AwaitingInput) => seen_active = true,
            Some(_) if seen_active => return,
            _ => {}
        }
        if sessions.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

/// One line as typed: a pasted trailing newline goes, anything else stays
/// (spaces in a password matter).
fn normalize(mut value: Zeroizing<String>) -> Result<Zeroizing<String>, EngineError> {
    while value.ends_with(['\n', '\r']) {
        value.pop();
    }
    if value.trim().is_empty() {
        return Err(other("Enter the secret first"));
    }
    if value.len() > MAX_VALUE_BYTES {
        return Err(other("That secret is too long"));
    }
    if value.contains(['\n', '\r']) {
        return Err(other("Secrets are one line"));
    }
    Ok(value)
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

/// Wrap the service the account relay serves: the edge can read relay
/// frames, so a secret is never asked for or answered through it.
pub fn refuse_over_relay(
    inner: Arc<dyn halterio_rpc::RpcService>,
) -> Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            if refused_over_relay(method) {
                return Err(halterio_rpc::RpcError::Failed(RELAY_REFUSAL.into()));
            }
            // H15: an outside call is handed over on its own computer.
            if method == halterio_rpc::methods::DELIVER_AUTOMATION_WEBHOOK {
                return Err(halterio_rpc::RpcError::Failed(
                    crate::automations::WEBHOOK_RELAY_REFUSAL.into(),
                ));
            }
            // Halterio bot: a task is handed over on its own computer.
            if method == halterio_rpc::methods::DELIVER_BOT_TASK {
                return Err(halterio_rpc::RpcError::Failed(
                    crate::rpc::BOT_TASK_RELAY_REFUSAL.into(),
                ));
            }
            // IM37: a skill is fetched and installed only over Direct Link.
            if crate::skills_manager::refused_over_relay(method) {
                return Err(halterio_rpc::RpcError::Failed(
                    crate::skills_manager::RELAY_REFUSAL.into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

pub(crate) const RELAY_REFUSAL: &str = "Secrets travel only over an end-to-end encrypted \
     connection. Answer this on the device the agent runs on, or pair with it (Settings → Remote \
     access).";

pub(crate) fn refused_over_relay(method: &str) -> bool {
    matches!(
        method,
        halterio_rpc::methods::REQUEST_SECRET
            | halterio_rpc::methods::ANSWER_SECRET_REQUEST
            // A project variable's value (IM17) is a secret too, set or
            // shown.
            | halterio_rpc::methods::SET_PROJECT_VARIABLES
            | halterio_rpc::methods::REVEAL_PROJECT_VARIABLE
            // So are the ignored files a project copy carries (T14: `.env`).
            | halterio_rpc::methods::READ_PROJECT_COPY_FILE
            | halterio_rpc::methods::WRITE_PROJECT_COPY_FILE
            // and the copy that moves them, which only the person's own app
            // runs.
            | halterio_rpc::methods::COPY_PROJECT
            // So is a connector's token (IM9), and the servers a session's
            // or an automation run's MCP server starts carry theirs.
            | halterio_rpc::methods::SAVE_CONNECTOR
            | halterio_rpc::methods::GET_SESSION_CONNECTORS
            | halterio_rpc::methods::GET_AUTOMATION_RUN_TOOLS
            // So is a webhook's signing key (H15).
            | halterio_rpc::methods::SET_AUTOMATION_WEBHOOK_KEY
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Turns {
        sessions: watch::Sender<Vec<Session>>,
        awaiting: Mutex<Vec<(String, bool)>>,
    }

    impl Turns {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                sessions: watch::channel(Vec::new()).0,
                awaiting: Mutex::new(Vec::new()),
            })
        }

        fn set(&self, chat_id: &str, status: SessionStatus) {
            self.sessions.send_modify(|sessions| {
                sessions.retain(|s| s.chat_id != chat_id);
                sessions.push(Session {
                    chat_id: chat_id.into(),
                    device_id: "d".into(),
                    status,
                    started_at: None,
                    updated_at: Utc::now(),
                    last_completed_turn: None,
                    last_turn_outcome: None,
                    terminal_activity: None,
                    running_subagents: 0,
                    open_dialogs: Vec::new(),
                });
            });
        }
    }

    impl ChatTurns for Turns {
        fn sessions(&self) -> watch::Receiver<Vec<Session>> {
            self.sessions.subscribe()
        }

        fn set_awaiting_user(&self, chat_id: &str, awaiting: bool) {
            self.awaiting
                .lock()
                .unwrap()
                .push((chat_id.into(), awaiting));
        }
    }

    fn ask(delivery: SecretDelivery) -> Ask {
        Ask {
            chat_id: "chat-1".into(),
            label: "GitHub token".into(),
            reason: "To open the pull request".into(),
            placeholder: None,
            delivery,
            timeout: Duration::from_secs(60),
        }
    }

    async fn open_card(requests: &SecretRequests) -> SecretRequest {
        let mut watch = requests.watch();
        loop {
            if let Some(request) = watch.borrow_and_update().first().cloned() {
                return request;
            }
            watch.changed().await.unwrap();
        }
    }

    fn secret(value: &str) -> Answer {
        Answer::Save(Zeroizing::new(value.to_string()))
    }

    #[tokio::test]
    async fn a_saved_secret_becomes_a_one_use_reference_for_its_chat() {
        let dir = tempfile::tempdir().unwrap();
        let turns = Turns::new();
        let requests = SecretRequests::open(dir.path(), turns.clone());
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::SecretRef)).await }
        });
        let card = open_card(&requests).await;
        assert_eq!(card.label, "GitHub token");
        let card_json = serde_json::to_string(&card).unwrap();
        requests.answer("chat-1", &card.id, secret("ghp_s3cret\n")).unwrap();
        let Outcome::Ref(secret_ref) = waiting.await.unwrap().unwrap() else {
            panic!("expected a reference");
        };
        assert!(is_secret_ref(&secret_ref));
        assert!(!card_json.contains("ghp_s3cret"));
        assert!(requests.watch().borrow().is_empty(), "the card closed");
        assert!(!requests.has_ref(&secret_ref, "chat-2"));
        assert!(requests.consume_ref(&secret_ref, "chat-2").is_err());
        assert_eq!(
            requests.consume_ref(&secret_ref, "chat-1").unwrap().as_str(),
            "ghp_s3cret"
        );
        assert!(requests.consume_ref(&secret_ref, "chat-1").is_err(), "one use");
        assert_eq!(
            *turns.awaiting.lock().unwrap(),
            vec![("chat-1".to_string(), true), ("chat-1".to_string(), false)]
        );
    }

    #[tokio::test]
    async fn a_file_delivery_writes_an_owner_only_file() {
        let dir = tempfile::tempdir().unwrap();
        let requests = SecretRequests::open(dir.path(), Turns::new());
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::File)).await }
        });
        let card = open_card(&requests).await;
        requests.answer("chat-1", &card.id, secret("123456")).unwrap();
        let Outcome::File(path) = waiting.await.unwrap().unwrap() else {
            panic!("expected a file");
        };
        assert!(path.starts_with(dir.path().join(FILES_DIR)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "123456");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[tokio::test]
    async fn declining_tells_the_agent_not_to_ask_again() {
        let dir = tempfile::tempdir().unwrap();
        let requests = SecretRequests::open(dir.path(), Turns::new());
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::SecretRef)).await }
        });
        let card = open_card(&requests).await;
        assert!(requests.answer("chat-2", &card.id, Answer::Decline).is_err(), "another chat");
        requests.answer("chat-1", &card.id, Answer::Decline).unwrap();
        let outcome = waiting.await.unwrap().unwrap();
        assert_eq!(outcome, Outcome::Ended(SecretRequestStatus::Declined));
        assert!(outcome.to_json()["note"].as_str().unwrap().contains("Don't ask"));
        assert!(requests.answer("chat-1", &card.id, Answer::Decline).is_err(), "closed");
    }

    #[tokio::test]
    async fn an_empty_answer_keeps_the_card_open() {
        let dir = tempfile::tempdir().unwrap();
        let requests = SecretRequests::open(dir.path(), Turns::new());
        let _waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::SecretRef)).await }
        });
        let card = open_card(&requests).await;
        assert!(requests.answer("chat-1", &card.id, secret("  \n")).is_err());
        assert_eq!(requests.watch().borrow().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_card_closes_when_the_turn_ends_or_time_runs_out() {
        let dir = tempfile::tempdir().unwrap();
        let turns = Turns::new();
        turns.set("chat-1", SessionStatus::Working);
        let requests = SecretRequests::open(dir.path(), turns.clone());
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::SecretRef)).await }
        });
        let card = open_card(&requests).await;
        turns.set("chat-1", SessionStatus::Idle);
        assert_eq!(
            waiting.await.unwrap().unwrap(),
            Outcome::Ended(SecretRequestStatus::Cancelled)
        );
        assert!(requests.answer("chat-1", &card.id, secret("late")).is_err());

        let outcome = requests.request(ask(SecretDelivery::SecretRef)).await.unwrap();
        assert_eq!(outcome, Outcome::Ended(SecretRequestStatus::TimedOut));
        assert!(requests.watch().borrow().is_empty());
    }

    #[tokio::test]
    async fn an_answer_after_the_agent_left_is_thrown_away() {
        let dir = tempfile::tempdir().unwrap();
        let requests = SecretRequests::open(dir.path(), Turns::new());
        let waiting = tokio::spawn({
            let requests = requests.clone();
            async move { requests.request(ask(SecretDelivery::File)).await }
        });
        let card = open_card(&requests).await;
        waiting.abort();
        let _ = waiting.await;
        assert!(requests.watch().borrow().is_empty(), "the card closed with the call");
        assert!(requests.answer("chat-1", &card.id, secret("x")).is_err());
        let files = std::fs::read_dir(dir.path().join(FILES_DIR))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(files, 0);
    }

    #[test]
    fn old_files_are_swept() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join(FILES_DIR);
        std::fs::create_dir_all(&files).unwrap();
        let old = files.join("old");
        std::fs::write(&old, "x").unwrap();
        let file = std::fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(SystemTime::now() - FILE_TTL - Duration::from_secs(60))
            .unwrap();
        drop(file);
        let fresh = files.join("fresh");
        std::fs::write(&fresh, "y").unwrap();
        let _requests = SecretRequests::open(dir.path(), Turns::new());
        assert!(!old.exists());
        assert!(fresh.exists());
    }

    #[test]
    fn only_requests_and_answers_are_refused_over_the_relay() {
        use halterio_rpc::methods;
        assert!(refused_over_relay(methods::REQUEST_SECRET));
        assert!(refused_over_relay(methods::ANSWER_SECRET_REQUEST));
        assert!(!refused_over_relay(methods::WATCH_SECRET_REQUESTS));
        // Connector tokens (IM9), and the servers an MCP server starts.
        assert!(refused_over_relay(methods::SAVE_CONNECTOR));
        assert!(refused_over_relay(methods::GET_SESSION_CONNECTORS));
        assert!(refused_over_relay(methods::GET_AUTOMATION_RUN_TOOLS));
        assert!(!refused_over_relay(methods::LIST_CONNECTORS));
        assert!(!refused_over_relay(methods::REMOVE_CONNECTOR));
        // A webhook's signing key (H15).
        assert!(refused_over_relay(methods::SET_AUTOMATION_WEBHOOK_KEY));
    }

    /// H15: the service the account relay serves refuses a webhook's key
    /// and an outside call, and lets the rest through.
    #[tokio::test]
    async fn the_relay_refuses_a_webhook_key_and_a_call() {
        use halterio_rpc::{RpcError, RpcReply, RpcService, methods};
        struct Echo;
        #[async_trait::async_trait]
        impl RpcService for Echo {
            async fn handle(
                &self,
                _: &str,
                _: serde_json::Value,
            ) -> Result<RpcReply, RpcError> {
                RpcReply::value(&serde_json::json!({ "ok": true }))
            }
        }
        let relay = refuse_over_relay(Arc::new(Echo));
        for method in [
            methods::SET_AUTOMATION_WEBHOOK_KEY,
            methods::DELIVER_AUTOMATION_WEBHOOK,
            methods::DELIVER_BOT_TASK,
        ] {
            let refused = relay.handle(method, serde_json::json!({})).await;
            assert!(matches!(refused, Err(RpcError::Failed(_))), "{method}");
        }
        assert!(
            relay
                .handle(methods::LIST_AUTOMATIONS, serde_json::json!({}))
                .await
                .is_ok()
        );
    }
}
