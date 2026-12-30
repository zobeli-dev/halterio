//! Automations: agent runs that start without a person typing
//! (docs/design/automations.md).
//!
//! The service lives in the engine, so it runs whenever the engine does —
//! with the app window closed and under `halterio headless`. One loop owns
//! the schedule (a single timer at the next due time, capped at a minute so
//! a sleep is noticed), the queue, the run monitor and the trigger watchers.
//! Every run is a normal chat, so the person reviews it where they already
//! work; the run records are device-local.
//!
//! - [`schedule`]: next-run math, the fixed offset, catch-up, quiet hours.
//! - [`triggers`]: git ref watches and `gh` PR pollers.
//! - [`folder`]: new files in a watched folder.
//! - [`chain`]: "when another automation finishes" triggers.
//! - [`preflight`]: built-in checks and the script runner.
//! - [`template`]: prompt templates and the untrusted event block.
//! - [`store`]: `automations.json`, `automation-runs.sqlite3`, memory.
//! - [`webhook`]: calls from outside, delivered on this computer (H15).
//! - [`unheld`]: levels the agent can't hold here, and the person's choice.
//! - [`host`]: the engine side — chats, commands, sessions, banners.

mod chain;
mod filters;
mod folder;
mod host;
mod linear;
mod linear_oauth;
mod preflight;
pub(crate) mod proc;
mod schedule;
mod stop_condition;
mod store;
mod template;
mod triggers;
mod unheld;
mod watchers;
mod webhook;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use halterio_proto::automations::{
    ActionKind, Automation, AutomationRun, AutomationView, AutomationsSnapshot, CheckoutMode,
    DayActivity, DiffStat, GitEvent, LINEAR_INTEGRATION, LevelPlan, LevelSupport, MAX_MEMORY_BYTES,
    MAX_NAME_CHARS, MAX_PROMPT_BYTES, MAX_SUMMARY_BYTES, NotifyMode, Outcome, PendingChange,
    PrEvent, Preflight, PreflightReport, PromptFile, RunStatus, RunTrigger, SchedulePreset,
    SkipReason, TRUSTED_AUTHOR_ASSOCIATIONS, Trigger, TriggerKind, UnheldRuns, describe_trigger,
};
use halterio_proto::secret_requests::is_secret_ref;
use halterio_proto::{ChatConfig, HarnessId, SandboxLevel, Session, SessionStatus};
use tokio::sync::{Notify, mpsc, watch};

use crate::EngineError;
use crate::sessions::Decision;
pub(crate) use host::EngineHost;
pub(crate) use webhook::WEBHOOK_RELAY_REFUSAL;
pub use watchers::WatchSpec;
use schedule::{QuietWindow, Schedule};
use store::{AutomationState, RunPayload, Store};
use template::{EventData, Vars};

/// A run that never shows activity is failed after this long.
const NEVER_STARTED: TimeDelta = TimeDelta::minutes(10);
/// After a timeout interrupt, give up waiting for the run to end.
const TIMEOUT_GRACE: TimeDelta = TimeDelta::minutes(3);
/// Consecutive failures that pause an automation.
const PAUSE_AFTER: u32 = 5;
/// Consecutive failures that notify (then it goes quiet).
const NOTIFY_FAILURES: [u32; 4] = [1, 3, 9, 27];
/// The loop's longest sleep: a sleeping machine is noticed within a minute
/// of waking (monotonic timers stop while it sleeps).
const MAX_SLEEP: Duration = Duration::from_secs(60);
const PROMPT_DIR: &str = ".halterio/automations";
const MAX_AUTOMATIONS: usize = 100;
const MAX_PENDING: usize = 20;
const ACTIVITY_DAYS: i64 = 30;
/// Keys inside the Linear integration's secrets.
const LINEAR_KEY: &str = "LINEAR_API_KEY";
const LINEAR_USER: &str = "user";
const LINEAR_ACCESS: &str = "access";
const LINEAR_REFRESH: &str = "refresh";
const LINEAR_EXPIRES: &str = "expiresAt";

fn stored_tokens(values: &BTreeMap<String, String>) -> Option<linear_oauth::Tokens> {
    Some(linear_oauth::Tokens {
        access: values.get(LINEAR_ACCESS)?.clone(),
        refresh: values.get(LINEAR_REFRESH).cloned(),
        expires_at: values.get(LINEAR_EXPIRES)?.parse().ok()?,
    })
}

fn token_values(tokens: &linear_oauth::Tokens, user: &str) -> BTreeMap<String, String> {
    let mut values = BTreeMap::from([
        (LINEAR_ACCESS.to_string(), tokens.access.clone()),
        (LINEAR_EXPIRES.to_string(), tokens.expires_at.to_rfc3339()),
        (LINEAR_USER.to_string(), user.to_string()),
    ]);
    if let Some(refresh) = &tokens.refresh {
        values.insert(LINEAR_REFRESH.to_string(), refresh.clone());
    }
    values
}

/// "Connect with Linear" in flight.
#[derive(Default)]
enum LoginStatus {
    #[default]
    Idle,
    Pending(tokio::task::JoinHandle<()>),
    Done(String),
    Failed(String),
}

#[async_trait::async_trait]
impl linear::LinearAuth for Automations {
    async fn authorization(&self) -> Result<String, String> {
        self.linear_authorization().await
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn other(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

// ---- the engine side --------------------------------------------------------

pub(crate) trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// A project (space) on this device.
#[derive(Debug, Clone)]
pub(crate) struct Project {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub github_repo: Option<String>,
}

/// Why a look-around (H14) of a session taken out of the Hive skips.
pub(crate) const LEFT_THE_HIVE: &str = "the session isn’t in the Hive any more";

#[derive(Debug, Clone)]
pub(crate) struct ChatInfo {
    pub archived: bool,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    /// A bug the person paused (H11): a scheduled message to it skips.
    pub paused: bool,
    /// A bug in the Hive. A look-around (H14) for a session taken out of
    /// the Hive skips.
    pub bug: bool,
    /// The chat's agent and level, which a `message_chat` run uses
    /// ([`unheld::message_check`]). `None` for a chat without a config.
    pub harness: Option<HarnessId>,
    pub sandbox: Option<SandboxLevel>,
    /// The host holds every run in it to a level (`crate::agent_gate`).
    pub held: bool,
}

pub(crate) struct StartChat {
    pub chat_id: String,
    pub project: Project,
    pub title: String,
    pub config: ChatConfig,
    pub prompt: String,
    pub auto_approve: bool,
    pub worktree_base: Option<String>,
    /// It runs with Full access because its agent can't hold its level
    /// here, as somebody chose (DAN-120).
    pub unheld: Option<Decision>,
}

/// What the service needs from the engine; tests use a fake.
#[async_trait::async_trait]
pub(crate) trait Host: Send + Sync {
    fn project(&self, id: &str) -> Option<Project>;
    fn chat(&self, id: &str) -> Option<ChatInfo>;
    /// Create the chat and queue its first run.
    async fn start_chat(&self, spec: StartChat) -> Result<(), String>;
    /// Send to an existing chat: a run when idle, a steer when working
    /// (only when `may_steer`; otherwise a working session refuses it).
    /// `unheld` says what the run does when its agent can't hold the chat's
    /// level. Returns the chat's completed-turn marker before the send.
    async fn send_to_chat(
        &self,
        chat_id: &str,
        text: &str,
        auto_approve: bool,
        may_steer: bool,
        unheld: Option<Decision>,
    ) -> Result<Option<String>, String>;
    async fn interrupt(&self, chat_id: &str);
    fn archive_chat(&self, chat_id: &str);
    async fn remove_worktree(&self, repo: &Path, worktree: &Path) -> Result<(), String>;
    fn notify(&self, title: &str, body: &str, chat_id: Option<&str>);
    fn sessions(&self) -> Option<watch::Receiver<Vec<Session>>>;
    /// The chat's last agent reply: what a stop condition reads when the
    /// run didn't report ([`stop_condition`]).
    fn last_reply(&self, _chat_id: &str) -> Option<String> {
        None
    }
    /// One text-only answer under the generated-text model setting, for a
    /// stop condition. `None` when no model answered.
    async fn stop_check(&self, _harness: HarnessId, _prompt: &str) -> Option<String> {
        None
    }
    /// Where a chat on this device runs, for a watcher set from it
    /// (DAN-111). `None` when the chat isn't this device's or has no project.
    fn chat_home(&self, _chat_id: &str) -> Option<ChatHome> {
        None
    }
    /// Show a watcher's "Waiting on …" line in its chat
    /// (docs/design/waiting.md).
    fn show_watcher_line(&self, _chat_id: &str, _on: &str, _link: Option<&str>) {}
    /// End the chat's line, if it still shows the watcher that waited `on`.
    fn end_watcher_line(&self, _chat_id: &str, _on: &str) {}
    /// Hold every later run in `chat_id` to at most `level`, also after an
    /// engine restart (AG-9): the host's marks, `crate::agent_gate`.
    fn hold_chat(&self, _chat_id: &str, _level: SandboxLevel) {}
    /// Which agents hold a level on this computer, and what Settings say
    /// about the others.
    fn level_support(&self) -> LevelSupport;
}

/// Where a chat runs: its project and harness, and the approval setting of
/// its last run, so a watcher's message runs as the person's own would.
#[derive(Debug, Clone)]
pub(crate) struct ChatHome {
    pub project_id: String,
    pub harness: HarnessId,
    pub auto_approve: bool,
}

/// Chats that are automation runs, for the MCP server's `report_result`
/// (sessions.rs stamps `HALTERIO_AUTOMATION_RUN` on their agents).
static AUTOMATION_CHATS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Whether `prompt` is an automation run's message ([`template::compose`]):
/// a bug messaged on a schedule is told it isn't the person (the Hive, H4).
pub(crate) fn is_automation_message(prompt: &str) -> bool {
    prompt.starts_with(template::PREAMBLE_START)
}

/// Whether `prompt` is what a watcher sent when it fired
/// ([`template::compose_watcher`]).
pub(crate) fn is_watcher_message(prompt: &str) -> bool {
    prompt.starts_with(template::WATCHER_START)
}

pub(crate) fn is_automation_chat(chat_id: &str) -> bool {
    lock(&AUTOMATION_CHATS).contains(chat_id)
}

/// Marker in the automations folder: chats runs started before holds were
/// kept have been held once (F2-12).
const HOLDS_BACKFILLED: &str = ".held-chats-backfilled";

/// Live automation runs the harness must hold: a `new_chat` run, and a
/// `message_chat` run that brings outside text ([`holds_message_run`]).
static HELD_LIVE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Whether a run in `chat_id` is a live automation run held to the chat's
/// own level. Chats an automation started stay held after it through the
/// host's marks ([`Host::hold_chat`], `crate::agent_gate::Enforcement`,
/// AG-9). A watcher's wake or a timer's message isn't held (review F2-3):
/// it is the session's own agent at the session's own level, and on an
/// agent that holds no level holding it would refuse it.
pub(crate) fn enforced_chat(chat_id: &str) -> bool {
    lock(&HELD_LIVE).contains(chat_id)
}

/// Whether a `message_chat` run of `a` must be held: it brings outside text
/// and isn't a watcher's. The same rule [`unheld::message_check`] applies at
/// save.
pub(crate) fn holds_message_run(a: &Automation) -> bool {
    a.watcher.is_none() && a.brings_outside_text()
}

fn mark_automation_chat(chat_id: &str, live: bool) {
    let mut chats = lock(&AUTOMATION_CHATS);
    if live {
        chats.insert(chat_id.to_string());
    } else {
        chats.remove(chat_id);
    }
}

// The unattended profile's rules: `unheld.rs`.

fn harness_name(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "Claude Code",
        HarnessId::Codex => "Codex",
        HarnessId::Cursor => "Cursor",
        HarnessId::Devin => "Devin",
        HarnessId::Grok => "Grok",
        HarnessId::Hermes => "Hermes",
        HarnessId::Pi => "Pi",
        HarnessId::Opencode => "opencode",
        HarnessId::Antigravity => "Antigravity",
        HarnessId::Copilot => "Copilot",
        HarnessId::OhMyPi => "oh-my-pi",
        HarnessId::Mock => "Mock",
    }
}

// ---- the service ---------------------------------------------------------------

/// A run that's going: what the monitor knows.
#[derive(Debug, Clone)]
struct Live {
    run_id: String,
    /// When monitoring began (the start, or the engine's boot).
    since: DateTime<Utc>,
    saw_activity: bool,
    /// Picked up again after an engine restart.
    restored: bool,
}

/// PR events waiting out their coalescing window.
#[derive(Debug, Clone)]
struct Coalescing {
    automation_id: String,
    repo: String,
    pr: triggers::PullRequest,
    hits: Vec<triggers::PrHit>,
    due: DateTime<Utc>,
}

/// What a run ties to a pull request ([`Automations::run_pull_request_scope`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPullRequestScope {
    pub run_id: String,
    /// The pull request whose event started the run.
    pub pull_request: Option<String>,
    /// `owner/name` of the repository the run works in.
    pub repository: Option<String>,
    /// The run may post its one review on [`Self::pull_request`]: it is
    /// live, a pull request event started it, and its automation is one the
    /// person set to post reviews ([`Automation::pr_review`]).
    pub may_review: bool,
}

/// Serializes review claims ([`Automations::claim_review`]).
static REVIEW_CLAIMS: Mutex<()> = Mutex::new(());

/// Review F2-2: an automation made from a template while it told runs to use
/// `gh`, and never edited since, gets the template's prompt now (Halterio's
/// pull request tools), and the review templates their review switch.
fn refresh_gh_era_prompts(store: &Store) {
    let stale = store.read(|d| {
        d.automations.iter().any(|a| {
            a.prompt_file.is_none()
                && halterio_proto::automations::refreshed_template_prompt(&a.action.prompt)
                    .is_some()
        })
    });
    if !stale {
        return;
    }
    let refreshed = store.update(|d| {
        for a in &mut d.automations {
            if a.prompt_file.is_some() {
                continue;
            }
            if let Some((id, prompt)) =
                halterio_proto::automations::refreshed_template_prompt(&a.action.prompt)
            {
                a.action.prompt = prompt;
                if halterio_proto::automations::REVIEW_TEMPLATES.contains(&id) {
                    a.pr_review = true;
                }
            }
        }
        Ok(())
    });
    if let Err(err) = refreshed {
        tracing::warn!(error = %err, "automations: couldn't move template prompts off gh");
    }
}

/// What starts a run.
#[derive(Debug, Clone)]
struct Fire {
    trigger: RunTrigger,
    vars: Vars,
    event: EventData,
    base_ref: Option<String>,
    watch_ref: Option<String>,
    fetch: Option<String>,
    /// Coalesced events the run also answers for.
    also_claims: Vec<String>,
    /// Manual runs skip preflight and quiet hours.
    manual: bool,
}

impl Fire {
    fn manual(label: &str, now: DateTime<Utc>) -> Self {
        Self {
            trigger: RunTrigger {
                kind: TriggerKind::Manual,
                event_id: None,
                scheduled_for: None,
                fired_at: now,
                catch_up: false,
                label: label.to_string(),
            },
            vars: Vars::default(),
            event: EventData::default(),
            base_ref: None,
            watch_ref: None,
            fetch: None,
            also_claims: Vec::new(),
            manual: true,
        }
    }
}

struct Inner {
    store: Store,
    host: Arc<dyn Host>,
    clock: Arc<dyn Clock>,
    boot: DateTime<Utc>,
    wake: Notify,
    snapshot: watch::Sender<AutomationsSnapshot>,
    /// Serializes queue decisions (fire, dispatch, finish).
    gate: tokio::sync::Mutex<()>,
    live: Mutex<HashMap<String, Live>>,
    coalescing: Mutex<HashMap<(String, u64), Coalescing>>,
    /// Project id → GitHub `owner/name` (resolved once).
    repos: Mutex<HashMap<String, Option<String>>>,
    watchers: Mutex<Option<triggers::Watchers>>,
    started: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    login: Mutex<LoginStatus>,
    linear_refresh: tokio::sync::Mutex<()>,
    /// A Cloud computer: the engine is down only while the edge has the
    /// machine stopped, so times missed then read [`SkipReason::Missed`]
    /// ("the device was asleep"), not `EngineOffline`.
    stops_are_sleeps: AtomicBool,
}

/// Whether an engine on `platform` runs the automations loop. Every device
/// does, the Cloud computer included (it is an ordinary `linux` device,
/// cloud-computer.md section 1); a per-chat Cloud runner, which reports
/// [`halterio_proto::CLOUD_PLATFORM`], never does: it belongs to one chat
/// and is deleted with it.
pub fn runs_on_platform(platform: &str) -> bool {
    platform != halterio_proto::CLOUD_PLATFORM
}

/// What resolving an agent's change did.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// The saved automation, when approved.
    pub automation: Option<Automation>,
    /// `KEY (tool)` for each secretRef that was used up or expired before
    /// approval, left for the person to enter.
    pub missing_secrets: Vec<String>,
}

/// The automations service. Cheap to clone.
#[derive(Clone)]
pub struct Automations {
    inner: Arc<Inner>,
}

/// An [`Automations`] that doesn't keep it alive: for a listener the
/// sessions hold, since the automations hold the sessions.
#[derive(Clone)]
pub(crate) struct WeakAutomations(std::sync::Weak<Inner>);

impl WeakAutomations {
    pub(crate) fn upgrade(&self) -> Option<Automations> {
        self.0.upgrade().map(|inner| Automations { inner })
    }
}

impl Automations {
    pub(crate) fn downgrade(&self) -> WeakAutomations {
        WeakAutomations(Arc::downgrade(&self.inner))
    }

    pub(crate) fn open(root: &Path, host: Arc<dyn Host>) -> Result<Self, EngineError> {
        Self::open_with_clock(root, host, Arc::new(SystemClock))
    }

    pub(crate) fn open_with_clock(
        root: &Path,
        host: Arc<dyn Host>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, EngineError> {
        let store = Store::open(root)?;
        refresh_gh_era_prompts(&store);
        let boot = clock.now();
        let this = Self {
            inner: Arc::new(Inner {
                store,
                host,
                clock,
                boot,
                wake: Notify::new(),
                snapshot: watch::channel(AutomationsSnapshot::default()).0,
                gate: tokio::sync::Mutex::new(()),
                live: Mutex::new(HashMap::new()),
                coalescing: Mutex::new(HashMap::new()),
                repos: Mutex::new(HashMap::new()),
                watchers: Mutex::new(None),
                started: AtomicBool::new(false),
                task: Mutex::new(None),
                login: Mutex::new(LoginStatus::Idle),
                linear_refresh: tokio::sync::Mutex::new(()),
                stops_are_sleeps: AtomicBool::new(false),
            }),
        };
        // Chats automations started stay at their level (AG-9), through the
        // host's marks. Chats from before the level was kept take their
        // automation's profile once, at the first start that keeps marks
        // (review F2-12: not at every start, where a later profile change
        // would narrow every chat it ever started). A read that fails is
        // logged and tried again at the next start.
        let backfilled = root.join(HOLDS_BACKFILLED);
        if !backfilled.exists() {
            match this.inner.store.run_chats() {
                Ok(chats) => {
                    for (chat, automation) in chats {
                        if let Some(a) = this.inner.store.automation(&automation)
                            && a.action.kind == ActionKind::NewChat
                            && !a.action.full_access()
                        {
                            this.inner.host.hold_chat(&chat, a.action.effective_sandbox());
                        }
                    }
                    if let Err(err) = std::fs::write(&backfilled, b"1\n") {
                        tracing::warn!(error = %err, "automations: couldn't note the held-chat backfill");
                    }
                }
                Err(err) => {
                    tracing::error!(error = %err, "automations: couldn't read the chats runs started; their holds are backfilled at the next start");
                }
            }
        }
        // Runs that were going when the engine stopped are watched again.
        for run in this
            .inner
            .store
            .runs_with_status(&[RunStatus::Running, RunStatus::AwaitingInput])?
        {
            if let Some(chat) = &run.chat_id {
                mark_automation_chat(chat, true);
                let held = this
                    .inner
                    .store
                    .automation(&run.automation_id)
                    .is_some_and(|a| this.held_when_restored(&a, chat));
                if held {
                    lock(&HELD_LIVE).insert(chat.clone());
                }
                lock(&this.inner.live).insert(
                    chat.clone(),
                    Live {
                        run_id: run.id.clone(),
                        since: boot,
                        saw_activity: false,
                        restored: true,
                    },
                );
            }
        }
        this.publish();
        Ok(this)
    }

    fn now(&self) -> DateTime<Utc> {
        self.inner.clock.now()
    }

    /// Start the loop (once). Only where [`runs_on_platform`] says so.
    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        let task = tokio::spawn(async move { this.run_loop().await });
        *lock(&self.inner.task) = Some(task);
    }

    /// Whether the loop runs on this engine.
    pub fn is_running(&self) -> bool {
        self.inner.started.load(Ordering::SeqCst)
    }

    /// Mark this engine as a Cloud computer's: its stops are sleeps.
    pub fn set_stops_are_sleeps(&self, sleeps: bool) {
        self.inner.stops_are_sleeps.store(sleeps, Ordering::SeqCst);
    }

    /// The earliest scheduled run across enabled automations (offset
    /// included), for `halterio idle`: the edge wakes a stopped Cloud
    /// computer in time for it. `None` while the loop isn't running.
    pub fn next_scheduled_run(&self) -> Option<DateTime<Utc>> {
        if !self.is_running() {
            return None;
        }
        self.earliest_due()
    }

    fn earliest_due(&self) -> Option<DateTime<Utc>> {
        self.active().iter().filter_map(|a| self.next_due(a)).min()
    }

    pub fn stop(&self) {
        if let Some(task) = lock(&self.inner.task).take() {
            task.abort();
        }
        *lock(&self.inner.watchers) = None;
    }

    pub fn watch(&self) -> watch::Receiver<AutomationsSnapshot> {
        self.inner.snapshot.subscribe()
    }

    pub fn snapshot(&self) -> AutomationsSnapshot {
        self.inner.snapshot.borrow().clone()
    }

    async fn run_loop(self) {
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let linear_auth: Arc<dyn linear::LinearAuth> = Arc::new(self.clone());
        *lock(&self.inner.watchers) = Some(triggers::Watchers::new(
            self.state_dir(),
            events_tx,
            linear_auth,
        ));
        self.reconcile_watchers().await;
        let mut sessions = self.inner.host.sessions();
        loop {
            let now = self.now();
            self.tick(now).await;
            let sleep = self.next_wake(now);
            tokio::select! {
                _ = tokio::time::sleep(sleep) => {}
                _ = self.inner.wake.notified() => {}
                event = events_rx.recv() => {
                    match event {
                        Some(event) => self.on_trigger_event(event).await,
                        None => return,
                    }
                }
                changed = async {
                    match sessions.as_mut() {
                        Some(rx) => rx.changed().await.is_ok(),
                        None => std::future::pending().await,
                    }
                } => {
                    if changed {
                        let list = sessions.as_mut().map(|rx| rx.borrow_and_update().clone()).unwrap_or_default();
                        self.observe(&list).await;
                    } else {
                        sessions = None;
                    }
                }
            }
        }
    }

    fn state_dir(&self) -> PathBuf {
        self.inner
            .store
            .automation_dir("triggers")
            .unwrap_or_else(|_| std::env::temp_dir())
    }

    fn poke(&self) {
        self.inner.wake.notify_one();
    }

    // ---- definitions -------------------------------------------------

    /// Validate and store. `confirm_full_access` is the editor's second
    /// confirmation for `danger-full-access` and for "Run with Full access".
    /// Refused, with what to choose, while the agent can't hold the level
    /// here (DAN-120).
    pub fn save(
        &self,
        automation: Automation,
        confirm_full_access: bool,
    ) -> Result<Automation, EngineError> {
        self.save_as(automation, confirm_full_access, false)
    }

    /// `approved`: an agent wrote this version and the person approved its
    /// diff. One whose level doesn't hold is kept, and waits for the choice.
    fn save_as(
        &self,
        mut automation: Automation,
        confirm_full_access: bool,
        approved: bool,
    ) -> Result<Automation, EngineError> {
        let now = self.now();
        let existing = (!automation.id.is_empty())
            .then(|| self.inner.store.automation(&automation.id))
            .flatten();
        if !automation.id.is_empty() && existing.is_none() {
            return Err(other("Automation not found"));
        }
        if approved {
            unheld::keep_choice(existing.as_ref(), &mut automation);
        }
        if !confirm_full_access && unheld::needs_confirmation(&automation, existing.as_ref()) {
            return Err(other(
                "Full access needs a second confirmation: the agent can change anything on this computer.",
            ));
        }
        self.validate(&mut automation, now)?;
        let plan = self.check_level(&automation, !approved).map_err(other)?;
        // Taking the choice back is one too: it is kept, and waits.
        let taken_back = existing
            .as_ref()
            .is_some_and(|e| e.action.allow_full_access)
            && !automation.action.allow_full_access;
        if !approved
            && !taken_back
            && let LevelPlan::Unheld {
                level,
                runs: UnheldRuns::NeedsChoice,
            } = plan
        {
            return Err(other(self.choice_error(&automation, level)));
        }
        self.prepare_webhook(&mut automation, existing.as_ref())?;
        if automation.id.is_empty() {
            automation.id = format!("aut_{}", uuid::Uuid::new_v4().simple());
            automation.created_at = now;
        } else if let Some(existing) = &existing {
            automation.created_at = existing.created_at;
        }
        automation.updated_at = now;
        let mut secrets = self.absorb_secrets(&mut automation);
        let saved = automation.clone();
        self.keep_webhook_secret(&saved, &mut secrets);
        let reenabled = existing.as_ref().is_some_and(|e| !e.enabled) && saved.enabled;
        // The choice it waited for: what failed for want of it is over, and
        // the times it missed don't run.
        let chosen = saved.action.allow_full_access
            && existing
                .as_ref()
                .is_some_and(|e| !e.action.allow_full_access);
        self.inner.store.update(|d| {
            match d.automations.iter_mut().find(|a| a.id == saved.id) {
                Some(slot) => *slot = saved.clone(),
                None => {
                    if d.automations.len() >= MAX_AUTOMATIONS {
                        return Err(other(format!(
                            "A device can have at most {MAX_AUTOMATIONS} automations"
                        )));
                    }
                    d.automations.push(saved.clone());
                }
            }
            let state = d.state.entry(saved.id.clone()).or_default();
            // Schedules count from now: a new or re-enabled automation
            // never catches up on times before it existed.
            if state.last_check.is_none() || reenabled || chosen {
                state.last_check = Some(now);
            }
            if chosen {
                state.paused_error = None;
                state.consecutive_failures = 0;
            }
            state.agent_written = approved;
            if reenabled {
                state.stopped = None;
            }
            Ok(())
        })?;
        self.inner.store.set_tool_secrets(&saved.id, secrets)?;
        self.changed();
        let mut saved = saved;
        self.mark_ready(&mut saved);
        Ok(saved)
    }

    /// Tool secrets out of the definition and into the private store. An
    /// empty value keeps the stored one; keys that are gone are dropped.
    fn absorb_secrets(&self, a: &mut Automation) -> BTreeMap<String, BTreeMap<String, String>> {
        let stored = if a.id.is_empty() {
            BTreeMap::new()
        } else {
            self.inner.store.tool_secrets(&a.id)
        };
        let mut out = BTreeMap::new();
        for tool in &mut a.tools {
            let old = stored.get(&tool.name);
            let mut env = BTreeMap::new();
            for (key, value) in &mut tool.env {
                let value = std::mem::take(value);
                let kept = if value.trim().is_empty() {
                    old.and_then(|o| o.get(key)).cloned().unwrap_or_default()
                } else {
                    value.trim().to_string()
                };
                if !kept.is_empty() {
                    env.insert(key.clone(), kept);
                }
            }
            tool.ready = false;
            if !env.is_empty() {
                out.insert(tool.name.clone(), env);
            }
        }
        out
    }

    /// Views: a tool is ready when every value it needs is stored.
    fn mark_ready(&self, a: &mut Automation) {
        self.mark_signed(a);
        let stored = self.inner.store.tool_secrets(&a.id);
        for tool in &mut a.tools {
            let have = stored.get(&tool.name);
            tool.ready = tool
                .env
                .keys()
                .all(|k| have.and_then(|h| h.get(k)).is_some_and(|v| !v.is_empty()));
            for value in tool.env.values_mut() {
                value.clear();
            }
        }
    }

    /// The MCP servers a live run's agent may use, secrets included. Only
    /// the run's own Halterio MCP server asks, over local IPC.
    pub fn run_tools(&self, chat_id: &str) -> Result<Vec<halterio_proto::McpServer>, EngineError> {
        if !is_automation_chat(chat_id) {
            return Err(other("This chat is not a running automation"));
        }
        let run = self
            .inner
            .store
            .live_run_for_chat(chat_id)?
            .ok_or_else(|| other("This chat is not a running automation"))?;
        let Some(a) = self.inner.store.automation(&run.automation_id) else {
            return Ok(Vec::new());
        };
        let secrets = self.inner.store.tool_secrets(&a.id);
        Ok(a.tools
            .iter()
            .map(|tool| {
                let mut env = tool.env.clone();
                if let Some(stored) = secrets.get(&tool.name) {
                    for (k, v) in stored {
                        env.insert(k.clone(), v.clone());
                    }
                }
                env.retain(|_, v| !v.is_empty());
                halterio_proto::McpServer {
                    name: tool.name.clone(),
                    command: tool.command.clone(),
                    args: tool.args.clone(),
                    env,
                }
            })
            .collect())
    }

    fn validate(&self, a: &mut Automation, now: DateTime<Utc>) -> Result<(), EngineError> {
        let fail = |m: String| Err(other(m));
        if a.tools.len() > halterio_proto::automations::MAX_TOOLS {
            return fail(format!(
                "An automation can have at most {} tools",
                halterio_proto::automations::MAX_TOOLS
            ));
        }
        let mut names = HashSet::new();
        for tool in &mut a.tools {
            tool.name = tool.name.trim().to_lowercase();
            if !halterio_proto::automations::valid_tool_name(&tool.name) {
                return fail(format!(
                    "{:?} can't name a tool: use lowercase letters, digits, - and _",
                    tool.name
                ));
            }
            webhook::check_tool_name(&tool.name).map_err(other)?;
            if !names.insert(tool.name.clone()) {
                return fail(format!("Two tools are named {}", tool.name));
            }
            if tool.command.trim().is_empty() {
                return fail(format!("The {} tool needs a command", tool.name));
            }
        }
        a.name = a.name.trim().to_string();
        if a.name.is_empty() {
            return fail("Name the automation".into());
        }
        if a.name.chars().count() > MAX_NAME_CHARS {
            return fail(format!("Names have at most {MAX_NAME_CHARS} characters"));
        }
        let Some(project) = self.inner.host.project(&a.project_id) else {
            return fail("Pick a project on this device".into());
        };
        if a.triggers.is_empty() {
            return fail("Add at least one trigger".into());
        }
        if let Some(file) = &a.prompt_file {
            read_prompt_file(&project.path, file).map_err(other)?;
        }
        if a.action.prompt.len() > MAX_PROMPT_BYTES {
            return fail("The prompt is too long".into());
        }
        if a.action.prompt.trim().is_empty()
            && a.prompt_file.is_none()
            && a.action
                .skill
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
        {
            return fail("Write a prompt".into());
        }
        a.stop_when = a
            .stop_when
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        if a
            .stop_when
            .as_ref()
            .is_some_and(|c| c.chars().count() > halterio_proto::automations::MAX_STOP_WHEN_CHARS)
        {
            return fail("The stop condition is too long".into());
        }
        if a.stop_when.is_some() && a.stop_condition().is_none() {
            return fail("A stop condition needs a schedule or an event trigger".into());
        }
        for trigger in &a.triggers {
            match trigger {
                // H15: its hook id is the engine's (`prepare_webhook`).
                Trigger::Manual | Trigger::Webhook(_) => {}
                Trigger::Schedule(s) => {
                    Schedule::validate(s, now).map_err(other)?;
                    if s.preset == SchedulePreset::Once
                        && a.enabled
                        && s.at.is_some_and(|at| at <= now)
                    {
                        return fail("The one-time run is in the past".into());
                    }
                }
                Trigger::Git(g) => {
                    if g.events.is_empty() {
                        return fail("Pick a git event".into());
                    }
                }
                Trigger::Pr(p) => {
                    if p.events.is_empty() {
                        return fail("Pick a pull request event".into());
                    }
                    for f in &p.filters {
                        filters::validate(f).map_err(other)?;
                    }
                    if p.interval_minutes == Some(0) {
                        return fail("Poll at most every minute".into());
                    }
                }
                // Saving works before Linear is connected; the page asks for the key.
                Trigger::Linear(_) => {}
                Trigger::Automation(t) => {
                    chain::validate_trigger(t, &a.id, |id| {
                        self.inner.store.automation(id).is_some()
                    })
                    .map_err(other)?;
                }
                Trigger::Folder(f) => {
                    let folder = folder::resolve(&f.path).map_err(other)?;
                    // A folder the engine may not list would never fire.
                    if let Err(err) = std::fs::read_dir(&folder) {
                        return fail(format!("Halterio can’t read {}: {err}", f.path.trim()));
                    }
                    if f.recursive && folder::too_broad(&folder) {
                        return fail(format!(
                            "Watching {} with its subfolders is too broad: pick a smaller folder",
                            f.path.trim()
                        ));
                    }
                }
            }
        }
        if chain::upstreams(a).next().is_some() {
            let all = self.inner.store.read(|d| d.automations.clone());
            chain::check_graph(&all, a).map_err(other)?;
        }
        match a.action.kind {
            // Its level, and a message's: `check_level`.
            ActionKind::NewChat => {}
            ActionKind::MessageChat => {
                let target = a.action.chat.as_deref().map(str::trim).unwrap_or_default();
                match self.inner.host.chat(target) {
                    None => return fail("Pick the chat to message".into()),
                    Some(chat) if chat.archived => {
                        return fail("The chat to message is archived".into());
                    }
                    Some(_) => {}
                }
            }
        }
        let p = &a.policy;
        if !(1..=10).contains(&p.max_concurrent)
            || p.queue_depth > 50
            || !(1..=120).contains(&p.max_runs_per_hour)
            || !(1..=24 * 60).contains(&p.timeout_minutes)
        {
            return fail("A limit is out of range".into());
        }
        if let Some(quiet) = &p.quiet_hours {
            QuietWindow::parse(quiet, self.tz_of(a)).map_err(other)?;
        }
        if let Some(Preflight::Script { command, .. }) = &a.preflight
            && (command.trim().is_empty() || command.len() > 16 * 1024)
        {
            return fail("The preflight script needs a command".into());
        }
        if let Some(Preflight::NoOpenPrsMatching { filters: list }) = &a.preflight {
            for f in list {
                filters::validate(f).map_err(other)?;
            }
        }
        Ok(())
    }

    fn tz_of(&self, a: &Automation) -> chrono_tz::Tz {
        a.triggers
            .iter()
            .find_map(|t| match t {
                Trigger::Schedule(s) => schedule::parse_tz(&s.tz).ok(),
                _ => None,
            })
            .unwrap_or(chrono_tz::Tz::UTC)
    }

    pub fn delete(&self, id: &str) -> Result<(), EngineError> {
        let watcher = self.inner.store.automation(id).and_then(|a| {
            let on = a.watcher?.on;
            Some((a.action.chat?, on))
        });
        self.inner.store.update(|d| {
            let before = d.automations.len();
            d.automations.retain(|a| a.id != id);
            if d.automations.len() == before {
                return Err(other("Automation not found"));
            }
            d.state.remove(id);
            d.pending.retain(|p| p.automation_id.as_deref() != Some(id));
            Ok(())
        })?;
        self.inner.store.delete_runs(id)?;
        self.inner.store.remove_files(id);
        lock(&self.inner.coalescing).retain(|(aut, _), _| aut != id);
        // A watcher's line goes with it (DAN-111). One that fired already
        // has none: its message ended it.
        if let Some((chat, on)) = watcher {
            self.inner.host.end_watcher_line(&chat, &on);
        }
        self.changed();
        Ok(())
    }

    /// Turning an automation on also clears its Error state.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<Automation, EngineError> {
        let now = self.now();
        let updated = self.inner.store.update(|d| {
            let a = d
                .automations
                .iter_mut()
                .find(|a| a.id == id)
                .ok_or_else(|| other("Automation not found"))?;
            a.enabled = enabled;
            a.updated_at = now;
            let a = a.clone();
            let state = d.state.entry(id.to_string()).or_default();
            if enabled {
                state.paused_error = None;
                state.consecutive_failures = 0;
                state.last_check = Some(now);
                state.stopped = None;
            }
            Ok(a)
        })?;
        self.changed();
        Ok(updated)
    }

    pub fn configure(&self, max_concurrent_runs: Option<u32>) -> Result<(), EngineError> {
        if let Some(max) = max_concurrent_runs {
            if !(1..=10).contains(&max) {
                return Err(other("Run between 1 and 10 automations at once"));
            }
            self.inner.store.update(|d| {
                d.settings.max_concurrent_runs = max;
                Ok(())
            })?;
        }
        self.changed();
        Ok(())
    }

    /// Definitions changed: re-plan the watchers, re-publish, wake the loop.
    fn changed(&self) {
        self.publish();
        self.poke();
        if self.inner.started.load(Ordering::SeqCst) {
            let this = self.clone();
            tokio::spawn(async move { this.reconcile_watchers().await });
        }
    }

    async fn reconcile_watchers(&self) {
        let mut wanted = triggers::Wanted::default();
        for a in self.active() {
            let Some(project) = self.inner.host.project(&a.project_id) else {
                continue;
            };
            for trigger in &a.triggers {
                match trigger {
                    Trigger::Git(g) => {
                        wanted.add_git(project.path.clone(), g.fetch_interval_minutes)
                    }
                    Trigger::Pr(p) => {
                        if let Some(repo) = self.repo_of(&project).await {
                            wanted.add_pr(repo, p.interval_minutes);
                        }
                    }
                    Trigger::Folder(f) => match folder::resolve(&f.path) {
                        Ok(dir) => wanted.add_folder(dir, f.recursive),
                        Err(err) => {
                            tracing::warn!(automation = %a.id, error = %err, "automations: folder trigger idle")
                        }
                    },
                    Trigger::Linear(_) => {
                        // The connection's identity: who, and how.
                        wanted.linear = self.inner.store.integration(LINEAR_INTEGRATION).map(|i| {
                            format!(
                                "{}:{}",
                                i.get(LINEAR_USER).cloned().unwrap_or_default(),
                                i.contains_key(LINEAR_KEY)
                            )
                        });
                    }
                    _ => {}
                }
            }
        }
        if let Some(watchers) = lock(&self.inner.watchers).as_mut() {
            watchers.reconcile(&wanted);
        }
    }

    // ---- integrations (the Linear trigger) ------------------------------

    /// Check the key with Linear and keep it for the device's Linear triggers.
    pub async fn connect_integration(&self, name: &str, key: &str) -> Result<String, EngineError> {
        if name != LINEAR_INTEGRATION {
            return Err(other(format!("Unknown integration {name}")));
        }
        let key = key.trim();
        if key.is_empty() {
            return Err(other("Paste a Linear API key"));
        }
        let user = linear::viewer(&linear::key_header(key))
            .await
            .map_err(other)?;
        self.inner.store.set_integration(
            name,
            Some(BTreeMap::from([
                (LINEAR_KEY.to_string(), key.to_string()),
                (LINEAR_USER.to_string(), user.clone()),
            ])),
        )?;
        self.changed();
        Ok(user)
    }

    pub fn disconnect_integration(&self, name: &str) -> Result<(), EngineError> {
        if let Some(token) = self
            .inner
            .store
            .integration(name)
            .and_then(|i| i.get(LINEAR_REFRESH).or(i.get(LINEAR_ACCESS)).cloned())
        {
            tokio::spawn(async move { linear_oauth::revoke(&token).await });
        }
        self.inner.store.set_integration(name, None)?;
        self.changed();
        Ok(())
    }

    /// Linear's teams and projects, for the trigger's pickers.
    pub async fn linear_catalog(&self) -> Result<serde_json::Value, EngineError> {
        let authorization = self.linear_authorization().await.map_err(other)?;
        linear::teams_and_projects(&authorization)
            .await
            .map_err(other)
    }

    /// The current `Authorization` header for Linear, renewing an OAuth
    /// token that's about to expire (one renewal at a time).
    pub(crate) async fn linear_authorization(&self) -> Result<String, String> {
        let read = || self.inner.store.integration(LINEAR_INTEGRATION);
        let values = read().ok_or("Linear isn't connected")?;
        if let Some(key) = values.get(LINEAR_KEY) {
            return Ok(linear::key_header(key));
        }
        let tokens = stored_tokens(&values).ok_or("Linear isn't connected")?;
        if !tokens.stale(self.now()) {
            return Ok(tokens.header());
        }
        let _renewing = self.inner.linear_refresh.lock().await;
        let values = read().ok_or("Linear isn't connected")?;
        let tokens = stored_tokens(&values).ok_or("Linear isn't connected")?;
        if !tokens.stale(self.now()) {
            return Ok(tokens.header());
        }
        let refresh = tokens
            .refresh
            .clone()
            .ok_or("Linear's sign-in expired. Connect Linear again.")?;
        let fresh = linear_oauth::refresh(&refresh)
            .await
            .map_err(|e| format!("Linear's sign-in expired ({e}). Connect Linear again."))?;
        let user = values.get(LINEAR_USER).cloned().unwrap_or_default();
        self.inner
            .store
            .set_integration(LINEAR_INTEGRATION, Some(token_values(&fresh, &user)))
            .map_err(|e| e.to_string())?;
        Ok(fresh.header())
    }

    /// "Connect with Linear": the consent URL for the browser. The engine
    /// waits for Linear's redirect in the background; poll for the result.
    pub async fn start_integration_login(&self, name: &str) -> Result<String, EngineError> {
        if name != LINEAR_INTEGRATION {
            return Err(other(format!("Unknown integration {name}")));
        }
        // A second click replaces the first sign-in (and frees its port).
        let previous = std::mem::take(&mut *lock(&self.inner.login));
        if let LoginStatus::Pending(task) = previous {
            task.abort();
            // Let the aborted wait drop its listener before the port is bound again.
            let _ = task.await;
        }
        let (url, pending) = linear_oauth::start().await.map_err(other)?;
        let this = self.clone();
        let task = tokio::spawn(async move {
            let result = async {
                let tokens = pending.finish().await?;
                let user = linear::viewer(&tokens.header()).await?;
                this.inner
                    .store
                    .set_integration(LINEAR_INTEGRATION, Some(token_values(&tokens, &user)))
                    .map_err(|e| e.to_string())?;
                Ok::<String, String>(user)
            }
            .await;
            *lock(&this.inner.login) = match result {
                Ok(user) => LoginStatus::Done(user),
                Err(message) => LoginStatus::Failed(message),
            };
            this.changed();
        });
        *lock(&self.inner.login) = LoginStatus::Pending(task);
        Ok(url)
    }

    /// `{state: "pending"|"done"|"failed"|"idle", user?, message?}`;
    /// `cancel` stops a pending sign-in.
    pub fn poll_integration_login(&self, cancel: bool) -> serde_json::Value {
        let mut login = lock(&self.inner.login);
        if cancel {
            if let LoginStatus::Pending(task) = std::mem::take(&mut *login) {
                task.abort();
            }
            return serde_json::json!({ "state": "idle" });
        }
        match &*login {
            LoginStatus::Idle => serde_json::json!({ "state": "idle" }),
            LoginStatus::Pending(_) => serde_json::json!({ "state": "pending" }),
            LoginStatus::Done(user) => serde_json::json!({ "state": "done", "user": user }),
            LoginStatus::Failed(message) => {
                serde_json::json!({ "state": "failed", "message": message })
            }
        }
    }

    async fn repo_of(&self, project: &Project) -> Option<String> {
        if let Some(repo) = &project.github_repo {
            return Some(repo.clone());
        }
        if let Some(cached) = lock(&self.inner.repos).get(&project.id) {
            return cached.clone();
        }
        let repo = triggers::github_repo_of(&project.path).await;
        lock(&self.inner.repos).insert(project.id.clone(), repo.clone());
        repo
    }

    /// The automations that would send `chat_id` a message, watchers too: the
    /// enabled ones, and one that fired and whose message still waits its
    /// turn.
    pub fn messaging(&self, chat_id: &str) -> Result<Vec<Automation>, EngineError> {
        let mut to: Vec<Automation> = self.inner.store.read(|d| {
            d.automations
                .iter()
                .filter(|a| {
                    a.action.kind == ActionKind::MessageChat
                        && a.action.chat.as_deref() == Some(chat_id)
                })
                .cloned()
                .collect()
        });
        if to.iter().any(|a| !a.enabled) {
            let queued = self.inner.store.runs_with_status(&[RunStatus::Queued])?;
            to.retain(|a| a.enabled || queued.iter().any(|run| run.automation_id == a.id));
        }
        Ok(to)
    }

    /// Enabled, not paused, and not waiting for the person's choice.
    fn active(&self) -> Vec<Automation> {
        let enabled: Vec<Automation> = self.inner.store.read(|d| {
            d.automations
                .iter()
                .filter(|a| {
                    a.enabled && d.state.get(&a.id).is_none_or(|s| s.paused_error.is_none())
                })
                .cloned()
                .collect()
        });
        enabled
            .into_iter()
            .filter(|a| self.needs_choice(a).is_none())
            .collect()
    }

    // ---- pending changes from agents ------------------------------------

    /// An agent's create or update. It never takes effect directly: the
    /// person approves it with a diff (§4.8).
    pub fn propose(
        &self,
        automation_id: Option<&str>,
        mut proposed: Automation,
        requested_by_chat: Option<String>,
        note: Option<String>,
    ) -> Result<PendingChange, EngineError> {
        let now = self.now();
        if let Some(id) = automation_id {
            let current = self
                .inner
                .store
                .automation(id)
                .ok_or_else(|| other("Automation not found"))?;
            proposed.id = current.id.clone();
            proposed.created_at = current.created_at;
            // Posting reviews is the person's switch (F2-2).
            proposed.pr_review = current.pr_review;
            // So is running with Full access where nothing holds it.
            unheld::keep_choice(Some(&current), &mut proposed);
        } else {
            proposed.id = String::new();
            proposed.pr_review = false;
            unheld::keep_choice(None, &mut proposed);
        }
        self.validate(&mut proposed, now)?;
        // A level nothing holds here isn't refused: the card says so, and
        // the automation waits for the person's choice.
        self.check_level(&proposed, false).map_err(other)?;
        Self::strip_proposed_webhook(&mut proposed);
        // Agents never set secrets: the person enters them on the page, or
        // types them into the agent's request_secret card, whose one-use
        // secretRef stands in for the value until approval (`resolve_with`).
        for tool in &mut proposed.tools {
            for value in tool.env.values_mut() {
                if !is_secret_ref(value) {
                    value.clear();
                }
            }
        }
        let change = PendingChange {
            id: format!("chg_{}", uuid::Uuid::new_v4().simple()),
            automation_id: automation_id.map(str::to_string),
            proposed,
            requested_by_chat,
            note: note.map(|n| n.chars().take(500).collect()),
            created_at: now,
            unheld: None,
        };
        let stored = change.clone();
        self.inner.store.update(|d| {
            // One open proposal per automation: a newer one replaces it.
            if let Some(id) = &stored.automation_id {
                d.pending.retain(|p| p.automation_id.as_ref() != Some(id));
            }
            if d.pending.len() >= MAX_PENDING {
                return Err(other("Too many changes are waiting for approval"));
            }
            d.pending.push(stored.clone());
            Ok(())
        })?;
        let name = change.proposed.name.clone();
        self.inner.host.notify(
            "Automation change to approve",
            &format!("An agent proposed changes to \u{201c}{name}\u{201d}"),
            None,
        );
        self.publish();
        Ok(change)
    }

    /// Approve (applies it as the person's own save) or reject.
    pub fn resolve(
        &self,
        change_id: &str,
        approve: bool,
    ) -> Result<Option<Automation>, EngineError> {
        self.resolve_with(change_id, approve, &mut |_| None)
            .map(|resolved| resolved.automation)
    }

    /// [`Self::resolve`], swapping each secretRef in the tools' settings for
    /// its value through `take` (which uses it up, so a rejection discards
    /// them too). A ref `take` can't fill stays unset and is named in
    /// [`Resolved::missing_secrets`], for the person to enter on the page.
    pub fn resolve_with(
        &self,
        change_id: &str,
        approve: bool,
        take: &mut dyn FnMut(&str) -> Option<String>,
    ) -> Result<Resolved, EngineError> {
        let mut change = self
            .inner
            .store
            .read(|d| d.pending.iter().find(|p| p.id == change_id).cloned())
            .ok_or_else(|| other("That change is no longer pending"))?;
        let mut missing_secrets = Vec::new();
        for tool in &mut change.proposed.tools {
            for (key, value) in &mut tool.env {
                if !is_secret_ref(value) {
                    continue;
                }
                match take(value.as_str()) {
                    Some(secret) if approve => *value = secret,
                    _ => {
                        value.clear();
                        if approve {
                            missing_secrets.push(format!("{key} ({})", tool.name));
                        }
                    }
                }
            }
        }
        let result = if approve {
            // Approving the diff is the confirmation for full access it
            // names; one whose level doesn't hold here still waits for the
            // person's choice.
            Some(self.save_as(change.proposed, true, true)?)
        } else {
            None
        };
        self.inner.store.update(|d| {
            d.pending.retain(|p| p.id != change_id);
            Ok(())
        })?;
        self.changed();
        Ok(Resolved {
            automation: result,
            missing_secrets,
        })
    }

    /// Drop the proposed new automations that message a session gone for
    /// good (`gone`): a deleted bug's template timer (H7) would otherwise
    /// wait on the page forever, fail to approve and count toward
    /// [`MAX_PENDING`]. A proposed change to an existing automation stays:
    /// that one is the person's to reject. How many were dropped.
    pub(crate) fn drop_pending_to_gone(&self, gone: &dyn Fn(&str) -> bool) -> usize {
        let doomed = |p: &PendingChange| {
            p.automation_id.is_none()
                && p.proposed.action.kind == ActionKind::MessageChat
                && p.proposed.action.chat.as_deref().is_some_and(gone)
        };
        // Written only when there is one to drop: a delete sweep is common.
        if !self.inner.store.read(|d| d.pending.iter().any(|p| doomed(p))) {
            return 0;
        }
        let dropped = self.inner.store.update(|d| {
            let before = d.pending.len();
            d.pending.retain(|p| !doomed(p));
            Ok(before - d.pending.len())
        });
        match dropped {
            Ok(dropped) => {
                if dropped > 0 {
                    self.publish();
                }
                dropped
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't drop the changes waiting for deleted sessions");
                0
            }
        }
    }

    // ---- memory -----------------------------------------------------------

    pub fn memory(&self, id: &str) -> Result<String, EngineError> {
        self.inner
            .store
            .automation(id)
            .ok_or_else(|| other("Automation not found"))?;
        self.inner.store.memory(id)
    }

    pub fn set_memory(&self, id: &str, content: &str) -> Result<(), EngineError> {
        let automation = self
            .inner
            .store
            .automation(id)
            .ok_or_else(|| other("Automation not found"))?;
        if !automation.memory {
            return Err(other("Memory is off for this automation"));
        }
        if content.len() > MAX_MEMORY_BYTES {
            return Err(other("Memory holds at most 16 KiB; summarize older notes"));
        }
        self.inner.store.set_memory(id, content)
    }

    /// The automation whose run `chat_id` is (agent tools).
    pub fn automation_for_chat(&self, chat_id: &str) -> Option<String> {
        self.inner
            .store
            .latest_run_for_chat(chat_id)
            .ok()
            .flatten()
            .map(|r| r.automation_id)
    }

    /// What the run in `chat_id` ties to a pull request, for Halterio's pull
    /// request tools (review F2-2): the newest run there, the pull request
    /// whose event started it, and the repository it works in. `None` when
    /// no run of an automation here was in that chat.
    pub async fn run_pull_request_scope(&self, chat_id: &str) -> Option<RunPullRequestScope> {
        let run = self.inner.store.latest_run_for_chat(chat_id).ok().flatten()?;
        let (run, payload) = self.inner.store.run(&run.id).ok().flatten()?;
        let automation = self.inner.store.automation(&run.automation_id);
        let var = |name: &str| {
            payload
                .vars
                .get(name)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let on_pr = run.trigger.kind == TriggerKind::Pr;
        let pull_request = on_pr.then(|| var("pr.url")).flatten();
        let mut repository = on_pr.then(|| var("repo")).flatten();
        if repository.is_none()
            && let Some(a) = &automation
            && let Some(project) = self.inner.host.project(&a.project_id)
        {
            repository = self.repo_of(&project).await;
        }
        let may_review = on_pr
            && run.status.is_live()
            && automation
                .as_ref()
                .is_some_and(|a| a.pr_review && a.watcher.is_none());
        Some(RunPullRequestScope {
            run_id: run.id,
            pull_request,
            repository,
            may_review,
        })
    }

    /// Count one review against `run_id`'s allowance before it is posted
    /// ([`halterio_proto::run_pull_requests::REVIEWS_PER_RUN`]). An error
    /// when the run has used it up.
    pub fn claim_review(&self, run_id: &str) -> Result<(), EngineError> {
        // One claim at a time, so two calls can't both pass the count.
        let _claims = lock(&REVIEW_CLAIMS);
        let (_, mut payload) = self
            .inner
            .store
            .run(run_id)?
            .ok_or_else(|| other("This automation run is gone"))?;
        if payload.reviews_posted >= halterio_proto::run_pull_requests::REVIEWS_PER_RUN {
            return Err(other(
                "This run already posted its review; an automation run posts one",
            ));
        }
        payload.reviews_posted += 1;
        self.inner.store.save_payload(run_id, &payload)
    }

    /// Give back a claim whose review GitHub refused outright (nothing was
    /// posted), so the run can correct it and try again.
    pub fn release_review(&self, run_id: &str) {
        let _claims = lock(&REVIEW_CLAIMS);
        if let Ok(Some((_, mut payload))) = self.inner.store.run(run_id) {
            payload.reviews_posted = payload.reviews_posted.saturating_sub(1);
            if let Err(err) = self.inner.store.save_payload(run_id, &payload) {
                tracing::warn!(run = run_id, error = %err, "couldn't give back a review claim");
            }
        }
    }

    // ---- runs ------------------------------------------------------------------

    pub fn runs(
        &self,
        automation_id: Option<&str>,
        status: Option<RunStatus>,
        limit: usize,
    ) -> Result<Vec<AutomationRun>, EngineError> {
        let limit = limit.clamp(1, 500);
        let mut runs = match automation_id {
            Some(id) => self.inner.store.runs_for(id, 500)?,
            None => self
                .inner
                .store
                .recent_runs(self.now() - TimeDelta::days(90), 2000)?,
        };
        if let Some(status) = status {
            runs.retain(|r| r.status == status);
        }
        runs.truncate(limit);
        Ok(runs)
    }

    pub fn update_run(
        &self,
        run_id: &str,
        read: Option<bool>,
        archived: Option<bool>,
    ) -> Result<AutomationRun, EngineError> {
        let (mut run, _) = self
            .inner
            .store
            .run(run_id)?
            .ok_or_else(|| other("Run not found"))?;
        if let Some(read) = read {
            run.read = read;
        }
        if let Some(archived) = archived {
            run.archived = archived;
            if archived {
                run.read = true;
            }
        }
        self.inner.store.save_run(&run)?;
        self.publish();
        Ok(run)
    }

    pub fn mark_all_read(&self) -> Result<(), EngineError> {
        for mut run in self.snapshot().inbox {
            run.read = true;
            self.inner.store.save_run(&run)?;
        }
        self.publish();
        Ok(())
    }

    /// Cancel a queued run, or interrupt a live one.
    pub async fn cancel_run(&self, run_id: &str) -> Result<AutomationRun, EngineError> {
        let (run, _) = self
            .inner
            .store
            .run(run_id)?
            .ok_or_else(|| other("Run not found"))?;
        match run.status {
            RunStatus::Queued => {
                let _gate = self.inner.gate.lock().await;
                let mut run = run;
                run.status = RunStatus::Cancelled;
                run.finished_at = Some(self.now());
                self.inner.store.save_run(&run)?;
                self.publish();
                Ok(run)
            }
            status if status.is_live() => {
                if let Some(chat) = &run.chat_id {
                    self.inner.host.interrupt(chat).await;
                }
                self.finish(&run.id, RunStatus::Cancelled, None).await;
                Ok(self.inner.store.run(run_id)?.map(|(r, _)| r).unwrap_or(run))
            }
            _ => Err(other("The run already finished")),
        }
    }

    /// "Run now": the UI, the CLI, a paired device or an agent.
    pub async fn run_now(
        &self,
        id: &str,
        text: Option<String>,
        source: &str,
    ) -> Result<Vec<AutomationRun>, EngineError> {
        let automation = self
            .inner
            .store
            .automation(id)
            .ok_or_else(|| other("Automation not found"))?;
        if let Some(unheld) = self.needs_choice(&automation) {
            return Err(other(unheld.waiting_text(&automation)));
        }
        let mut fire = Fire::manual(source, self.now());
        if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
            fire.event.push("Text sent with the run", text);
        }
        let runs = self.fire(&automation, fire).await?;
        self.dispatch().await;
        self.publish();
        Ok(runs
            .into_iter()
            .map(|r| {
                self.inner
                    .store
                    .run(&r.id)
                    .ok()
                    .flatten()
                    .map(|(r, _)| r)
                    .unwrap_or(r)
            })
            .collect())
    }

    /// "Test preflight": run it once without starting anything.
    pub async fn test_preflight(&self, automation: &Automation) -> PreflightReport {
        let Some(preflight) = &automation.preflight else {
            return PreflightReport {
                run: true,
                reason: Some("No preflight: every event starts a run".into()),
                items: Vec::new(),
                error: None,
            };
        };
        let Some(project) = self.inner.host.project(&automation.project_id) else {
            return PreflightReport {
                run: false,
                reason: None,
                items: Vec::new(),
                error: Some("The project is missing on this device".into()),
            };
        };
        let id = if automation.id.is_empty() {
            "draft"
        } else {
            &automation.id
        };
        let state = self.inner.store.state(id);
        let repo = self.repo_of(&project).await;
        let verdict = preflight::run(
            preflight,
            preflight::Context {
                project_path: &project.path,
                dir: self
                    .inner
                    .store
                    .automation_dir(id)
                    .unwrap_or_else(|_| std::env::temp_dir()),
                watch_ref: None,
                seen: &state.seen_shas,
                event: serde_json::json!({ "kind": "manual", "test": true }),
                last_runs: self.inner.store.runs_for(id, 50).unwrap_or_default(),
                repo,
            },
        )
        .await;
        match verdict {
            preflight::Verdict::Run { .. } => PreflightReport {
                run: true,
                reason: None,
                items: Vec::new(),
                error: None,
            },
            preflight::Verdict::Skip(reason) => PreflightReport {
                run: false,
                reason: Some(reason),
                items: Vec::new(),
                error: None,
            },
            preflight::Verdict::Items(items) => PreflightReport {
                run: true,
                reason: Some(format!("{} item(s)", items.len())),
                items: items
                    .into_iter()
                    .map(
                        |i| serde_json::json!({ "id": i.id, "version": i.version, "vars": i.vars }),
                    )
                    .collect(),
                error: None,
            },
            preflight::Verdict::Error(error) => PreflightReport {
                run: false,
                reason: None,
                items: Vec::new(),
                error: Some(error),
            },
        }
    }

    pub fn prompt_files(&self, project_id: &str) -> Result<Vec<PromptFile>, EngineError> {
        let project = self
            .inner
            .host
            .project(project_id)
            .ok_or_else(|| other("Project not found on this device"))?;
        let dir = project.path.join(PROMPT_DIR);
        let mut files = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(files);
        };
        for entry in entries.flatten().take(200) {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.ends_with(".md") {
                continue;
            }
            let rel = format!("{PROMPT_DIR}/{name}");
            match read_prompt_file(&project.path, &rel) {
                Ok(file) => files.push(file),
                Err(err) => tracing::debug!(file = %rel, error = %err, "skipping prompt file"),
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    // ---- what agents report ------------------------------------------------

    /// `report_result` from an automation run's agent.
    pub async fn report_result(
        &self,
        chat_id: &str,
        outcome: Outcome,
        summary: &str,
    ) -> Result<AutomationRun, EngineError> {
        if outcome == Outcome::Unknown {
            return Err(other("status must be done, blocked, failed or no_action"));
        }
        let run = self
            .inner
            .store
            .live_run_for_chat(chat_id)?
            .or_else(|| {
                self.inner
                    .store
                    .latest_run_for_chat(chat_id)
                    .ok()
                    .flatten()
                    .filter(|r| {
                        r.finished_at
                            .is_some_and(|at| self.now() - at < TimeDelta::minutes(10))
                    })
            })
            .ok_or_else(|| other("report_result is only for automation runs"))?;
        let _gate = self.inner.gate.lock().await;
        let (mut run, payload) = self
            .inner
            .store
            .run(&run.id)?
            .ok_or_else(|| other("Run not found"))?;
        run.outcome = Some(outcome);
        run.summary = Some(truncate(summary.trim(), MAX_SUMMARY_BYTES)).filter(|s| !s.is_empty());
        self.inner.store.save_run(&run)?;
        // A report after the chat settled still files the run correctly.
        let mut settled = None;
        if run.status == RunStatus::Settled {
            let automation = self.inner.store.automation(&run.automation_id);
            if let Some(automation) = automation {
                self.file_settled(&automation, &mut run, &payload).await;
                self.inner.store.save_run(&run)?;
                settled = Some(automation);
            }
        }
        drop(_gate);
        if let Some(automation) = settled {
            self.start_followers(&automation, &run, &payload).await;
        }
        self.publish();
        Ok(run)
    }

    /// Self-reschedule: a run moves its automation's next run time.
    pub fn reschedule(
        &self,
        chat_id: &str,
        at: DateTime<Utc>,
    ) -> Result<AutomationRun, EngineError> {
        let now = self.now();
        let mut run = self
            .inner
            .store
            .live_run_for_chat(chat_id)?
            .ok_or_else(|| other("Only a running automation can move its next run"))?;
        let automation = self
            .inner
            .store
            .automation(&run.automation_id)
            .ok_or_else(|| other("Automation not found"))?;
        if !automation.allow_self_reschedule {
            return Err(other("This automation doesn't allow runs to reschedule it"));
        }
        if at <= now || at > now + TimeDelta::days(31) {
            return Err(other("Pick a time within the next 31 days"));
        }
        self.inner
            .store
            .update_state(&automation.id, |s| s.next_run_override = Some(at))?;
        run.notes.push(format!(
            "Moved the next run to {}",
            at.format("%Y-%m-%d %H:%M UTC")
        ));
        self.inner.store.save_run(&run)?;
        self.changed();
        Ok(run)
    }

    // ---- the loop --------------------------------------------------------------

    pub(crate) async fn tick(&self, now: DateTime<Utc>) {
        self.sweep_watchers(now);
        self.ask_for_choices();
        self.run_schedules(now).await;
        self.flush_coalesced(now).await;
        self.check_live(now).await;
        self.dispatch().await;
        self.publish();
    }

    fn next_wake(&self, now: DateTime<Utc>) -> Duration {
        let mut next = now + TimeDelta::from_std(MAX_SLEEP).unwrap_or_default();
        if let Some(at) = self.earliest_due() {
            next = next.min(at);
        }
        for c in lock(&self.inner.coalescing).values() {
            next = next.min(c.due);
        }
        (next - now)
            .to_std()
            .unwrap_or(Duration::from_millis(50))
            .clamp(Duration::from_millis(50), MAX_SLEEP)
    }

    /// When the automation next fires (including its offset).
    fn next_due(&self, a: &Automation) -> Option<DateTime<Utc>> {
        let state = self.inner.store.state(&a.id);
        let after = state.last_check.unwrap_or_else(|| self.now());
        let offset = TimeDelta::from_std(schedule::fixed_offset(&a.id)).unwrap_or_default();
        let mut best: Option<DateTime<Utc>> = state.next_run_override;
        for t in &a.triggers {
            if let Trigger::Schedule(s) = t
                && let Ok(schedule) = Schedule::parse(s)
                && let Some(at) = schedule.next_after(after)
            {
                best = Some(best.map_or(at, |b| b.min(at)));
            }
        }
        best.map(|at| at + offset)
    }

    async fn run_schedules(&self, now: DateTime<Utc>) {
        for a in self.active() {
            let state = self.inner.store.state(&a.id);
            let Some(last_check) = state.last_check else {
                let _ = self
                    .inner
                    .store
                    .update_state(&a.id, |s| s.last_check = Some(now));
                continue;
            };
            let offset = schedule::fixed_offset(&a.id);
            let until = now - TimeDelta::from_std(offset).unwrap_or_default();
            if until <= last_check {
                continue;
            }
            let after = last_check.max(now - schedule::CATCH_UP_WINDOW);
            let mut due: Vec<(DateTime<Utc>, String)> = Vec::new();
            let mut once_done = false;
            for t in &a.triggers {
                let Trigger::Schedule(s) = t else { continue };
                let Ok(schedule) = Schedule::parse(s) else {
                    continue;
                };
                for at in schedule.between(after, until, 60) {
                    due.push((at, describe_trigger(t)));
                }
                if s.preset == SchedulePreset::Once && schedule.next_after(until).is_none() {
                    once_done = true;
                }
            }
            let override_due = state.next_run_override.filter(|at| *at <= until);
            if let Some(at) = override_due {
                due.push((at, "the time a run picked".into()));
            }
            due.sort_by_key(|(at, _)| *at);
            due.dedup_by_key(|(at, _)| *at);
            let times: Vec<DateTime<Utc>> = due.iter().map(|(at, _)| *at).collect();
            let offline = (last_check < self.inner.boot
                && !self.inner.stops_are_sleeps.load(Ordering::SeqCst))
            .then_some(self.inner.boot);
            let plan = schedule::plan_due(&times, now, offset, a.policy.catch_up, offline);
            let label_of = |at: DateTime<Utc>| {
                due.iter()
                    .find(|(t, _)| *t == at)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_default()
            };
            for (at, reason) in &plan.skipped {
                let trigger = schedule_trigger(*at, now, false, label_of(*at));
                self.record_skip(&a, trigger, reason.clone(), now);
            }
            // Persist the check before firing: a crash mid-fire never refires
            // (the event id would stop it anyway).
            let _ = self.inner.store.update_state(&a.id, |s| {
                s.last_check = Some(until);
                if override_due.is_some() {
                    s.next_run_override = None;
                }
            });
            if let Some((at, catch_up)) = plan.fire {
                let mut fire = Fire::manual("", now);
                fire.manual = false;
                fire.trigger = schedule_trigger(at, now, catch_up, label_of(at));
                if catch_up {
                    let local = at.with_timezone(&self.tz_of(&a)).format("%H:%M");
                    self.inner.host.notify(
                        &a.name,
                        &format!("Running the missed {local} run"),
                        None,
                    );
                }
                if let Err(err) = self.fire(&a, fire).await {
                    tracing::warn!(automation = %a.id, error = %err, "scheduled run failed to fire");
                }
            }
            // A watcher removes itself once its message is out (DAN-111).
            if once_done && plan.fire.is_some() && a.watcher.is_none() {
                let _ = self.inner.store.update(|d| {
                    if let Some(slot) = d.automations.iter_mut().find(|x| x.id == a.id) {
                        slot.enabled = false;
                    }
                    Ok(())
                });
            }
        }
    }

    fn record_skip(
        &self,
        a: &Automation,
        trigger: RunTrigger,
        reason: SkipReason,
        now: DateTime<Utc>,
    ) {
        let run = new_run(a, trigger, RunStatus::Skipped, now);
        if let Some(event) = &run.trigger.event_id
            && !self
                .inner
                .store
                .claim_event(&a.id, event, &run.id, now)
                .unwrap_or(false)
        {
            return;
        }
        let mut run = run;
        run.skip_reason = Some(reason);
        run.read = true;
        run.finished_at = Some(now);
        if let Err(err) = self.inner.store.insert_run(&run, &RunPayload::default()) {
            tracing::warn!(error = %err, "recording a skipped automation run failed");
        }
    }

    /// Preflight, then queue (or record why not).
    async fn fire(&self, a: &Automation, fire: Fire) -> Result<Vec<AutomationRun>, EngineError> {
        let now = self.now();
        let mut run = new_run(a, fire.trigger.clone(), RunStatus::Queued, now);
        // Claim the event first: a failed preflight is never retried.
        {
            let _gate = self.inner.gate.lock().await;
            if self.watcher_fired(a) {
                return Ok(Vec::new());
            }
            let mut fresh = false;
            let mut claims: Vec<&String> = fire.also_claims.iter().collect();
            if let Some(event) = &fire.trigger.event_id {
                claims.push(event);
            }
            if claims.is_empty() {
                fresh = true;
            }
            for event in claims {
                if self.inner.store.claim_event(&a.id, event, &run.id, now)? {
                    fresh = true;
                }
            }
            if !fresh {
                return Ok(Vec::new());
            }
        }
        let Some(project) = self.inner.host.project(&a.project_id) else {
            run.status = RunStatus::Skipped;
            run.skip_reason = Some(SkipReason::MissingProject);
            run.finished_at = Some(now);
            self.inner.store.insert_run(&run, &RunPayload::default())?;
            return Ok(vec![run]);
        };
        let mut payload = RunPayload {
            vars: fire.vars.to_json(),
            event: fire.event.to_json(),
            base_ref: fire.base_ref.clone(),
            watch_ref: fire.watch_ref.clone(),
            fetch: fire.fetch.clone(),
            ..Default::default()
        };
        let mut items = Vec::new();
        if !fire.manual
            && let Some(preflight) = &a.preflight
        {
            let state = self.inner.store.state(&a.id);
            let repo = self.repo_of(&project).await;
            let verdict = preflight::run(
                preflight,
                preflight::Context {
                    project_path: &project.path,
                    dir: self.inner.store.automation_dir(&a.id)?,
                    watch_ref: fire.watch_ref.as_deref(),
                    seen: &state.seen_shas,
                    event: serde_json::json!({
                        "automationId": a.id,
                        "trigger": fire.trigger,
                        "vars": payload.vars,
                        "event": payload.event,
                    }),
                    last_runs: self.inner.store.runs_for(&a.id, 50)?,
                    repo,
                },
            )
            .await;
            let skip = match verdict {
                preflight::Verdict::Run { seen } => {
                    payload.seen = seen;
                    None
                }
                preflight::Verdict::Skip(reason) => Some(SkipReason::Preflight(reason)),
                preflight::Verdict::Error(error) => Some(SkipReason::PreflightError(error)),
                preflight::Verdict::Items(list) => {
                    items = list;
                    None
                }
            };
            if let Some(reason) = skip {
                run.status = RunStatus::Skipped;
                run.skip_reason = Some(reason);
                run.read = true;
                run.finished_at = Some(now);
                self.inner.store.insert_run(&run, &payload)?;
                self.publish();
                return Ok(vec![run]);
            }
        }
        let _gate = self.inner.gate.lock().await;
        if items.is_empty() {
            return Ok(vec![self.enqueue(a, run, payload, fire.manual, now)?]);
        }
        let mut out = Vec::new();
        for item in items {
            let key = format!("item:{}:{}", item.id, item.version);
            let mut item_run = new_run(a, fire.trigger.clone(), RunStatus::Queued, now);
            if !self
                .inner
                .store
                .claim_event(&a.id, &key, &item_run.id, now)?
            {
                continue;
            }
            item_run.trigger.label = format!("{} · item {}", fire.trigger.label, item.id);
            let mut item_payload = payload.clone();
            let mut vars = Vars::from_json(&payload.vars);
            vars.set("item.id", &item.id);
            vars.set("item.version", &item.version);
            let mut event = EventData::from_json(&payload.event);
            for (k, v) in &item.vars {
                let text = v
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                vars.set(format!("item.{k}"), &text);
                event.push(format!("Item {}: {k}", item.id), text);
            }
            item_payload.vars = vars.to_json();
            item_payload.event = event.to_json();
            out.push(self.enqueue(a, item_run, item_payload, fire.manual, now)?);
        }
        Ok(out)
    }

    /// Queue with the limits (call under the gate).
    fn enqueue(
        &self,
        a: &Automation,
        mut run: AutomationRun,
        mut payload: RunPayload,
        manual: bool,
        now: DateTime<Utc>,
    ) -> Result<AutomationRun, EngineError> {
        let skip =
            |mut run: AutomationRun, reason: SkipReason| -> Result<AutomationRun, EngineError> {
                run.status = RunStatus::Skipped;
                run.skip_reason = Some(reason);
                run.read = true;
                run.finished_at = Some(now);
                self.inner.store.insert_run(&run, &RunPayload::default())?;
                Ok(run)
            };
        // A timer comes again and a webhook call is given back for the
        // sender's redelivery (`deliver_webhook`); any other event (a Linear
        // issue, a pull request's comment, a git or folder change, a chained
        // run) never comes again, so it waits in the queue for the resume.
        if !manual && self.messages_paused_bug(a) && !waits_for_resume(&run) {
            return skip(run, SkipReason::Paused);
        }
        if !manual && self.looks_around_outside_the_hive(a) {
            return skip(run, SkipReason::Preflight(LEFT_THE_HIVE.into()));
        }
        let started = self
            .inner
            .store
            .started_since(&a.id, now - TimeDelta::hours(1))?;
        if started >= a.policy.max_runs_per_hour {
            return skip(run, SkipReason::RateLimited);
        }
        let mine = self
            .inner
            .store
            .runs_with_status(&[
                RunStatus::Queued,
                RunStatus::Running,
                RunStatus::AwaitingInput,
            ])?
            .into_iter()
            .filter(|r| r.automation_id == a.id)
            .collect::<Vec<_>>();
        let live = mine.iter().filter(|r| r.status.is_live()).count() as u32;
        let queued: Vec<&AutomationRun> = mine
            .iter()
            .filter(|r| r.status == RunStatus::Queued)
            .collect();
        // Quiet hours: wait until they end, once.
        if !manual
            && let Some(quiet) = &a.policy.quiet_hours
            && let Ok(window) = QuietWindow::parse(quiet, self.tz_of(a))
            && window.contains(now)
        {
            payload.not_before = Some(window.end_after(now));
            for older in &queued {
                if let Ok(Some((mut older, older_payload))) = self.inner.store.run(&older.id)
                    && older_payload.not_before.is_some()
                {
                    older.status = RunStatus::Skipped;
                    older.skip_reason = Some(SkipReason::QuietHours);
                    older.read = true;
                    older.finished_at = Some(now);
                    self.inner.store.save_run(&older)?;
                    self.give_back_webhook_call(&older);
                }
            }
        } else if live >= a.policy.max_concurrent && a.policy.queue_depth == 0 {
            return skip(run, SkipReason::PreviousRunning);
        } else if queued.len() as u32 >= a.policy.queue_depth.max(1) {
            return skip(run, SkipReason::QueueFull);
        }
        run.status = RunStatus::Queued;
        self.inner.store.insert_run(&run, &payload)?;
        self.poke();
        Ok(run)
    }

    /// Whether `a` is the look-around (H14) of a session taken out of the
    /// Hive, whose Overview with the timer's switch is gone: its runs nobody
    /// asked for skip (a preflight skip, which every app reads), and "Run
    /// now" still goes.
    fn looks_around_outside_the_hive(&self, a: &Automation) -> bool {
        a.action.kind == ActionKind::MessageChat
            && halterio_proto::hive::is_look_around(&a.action.prompt)
            && a.action
                .chat
                .as_deref()
                .and_then(|chat| self.inner.host.chat(chat))
                .is_some_and(|chat| !chat.bug)
    }

    /// A queued webhook call skipped after its sender was told it ran gives
    /// its event back, as `deliver_webhook` does for a call it skips, so the
    /// sender's redelivery is taken rather than "Already received".
    fn give_back_webhook_call(&self, run: &AutomationRun) {
        if run.trigger.kind == TriggerKind::Webhook
            && let Some(event) = &run.trigger.event_id
            && let Err(err) = self.inner.store.release_event(&run.automation_id, event)
        {
            tracing::warn!(error = %err, "giving a skipped webhook call back failed");
        }
    }

    /// Whether `a` messages a bug the person paused (H11): its runs nobody
    /// asked for skip, and "Run now" still goes.
    fn messages_paused_bug(&self, a: &Automation) -> bool {
        a.action.kind == ActionKind::MessageChat
            && a.action
                .chat
                .as_deref()
                .and_then(|chat| self.inner.host.chat(chat))
                .is_some_and(|chat| chat.paused)
    }

    /// Start queued runs within the limits.
    async fn dispatch(&self) {
        let now = self.now();
        let _gate = self.inner.gate.lock().await;
        let Ok(runs) = self.inner.store.runs_with_status(&[
            RunStatus::Queued,
            RunStatus::Running,
            RunStatus::AwaitingInput,
        ]) else {
            return;
        };
        let max = self.inner.store.settings().max_concurrent_runs.max(1) as usize;
        let mut live_total = runs.iter().filter(|r| r.status.is_live()).count();
        let mut live_by: HashMap<String, u32> = HashMap::new();
        for r in runs.iter().filter(|r| r.status.is_live()) {
            *live_by.entry(r.automation_id.clone()).or_default() += 1;
        }
        let active: HashSet<String> = self.active().into_iter().map(|a| a.id).collect();
        for run in runs.into_iter().filter(|r| r.status == RunStatus::Queued) {
            let Ok(Some((mut run, payload))) = self.inner.store.run(&run.id) else {
                continue;
            };
            let Some(a) = self.inner.store.automation(&run.automation_id) else {
                run.status = RunStatus::Cancelled;
                run.error = Some("The automation was deleted".into());
                run.finished_at = Some(now);
                let _ = self.inner.store.save_run(&run);
                continue;
            };
            // Queued before its agent stopped holding its level (its session
            // changed agents, Settings changed).
            if !active.contains(&a.id) && self.needs_choice(&a).is_some() {
                run.status = RunStatus::Skipped;
                run.skip_reason = Some(SkipReason::Preflight(unheld::NEEDS_CHOICE.into()));
                run.read = true;
                run.finished_at = Some(now);
                let _ = self.inner.store.save_run(&run);
                self.give_back_webhook_call(&run);
                continue;
            }
            if !active.contains(&a.id)
                && run.trigger.kind != TriggerKind::Manual
                && !is_its_one_time_run(&a, &run)
            {
                run.status = RunStatus::Skipped;
                run.skip_reason = Some(SkipReason::Disabled);
                run.read = true;
                run.finished_at = Some(now);
                let _ = self.inner.store.save_run(&run);
                continue;
            }
            if payload.not_before.is_some_and(|t| t > now) {
                continue;
            }
            // Queued before its bug was paused (quiet hours held it): a
            // timer skips now, as a new fire would (H11); an outside event,
            // a webhook call the sender was told ran among them, waits for
            // the resume. A look-around queued before its session left the
            // Hive skips now too (H14).
            let left = run.trigger.kind != TriggerKind::Manual
                && self.looks_around_outside_the_hive(&a);
            if left || run.trigger.kind != TriggerKind::Manual && self.messages_paused_bug(&a) {
                if !left && run.trigger.kind != TriggerKind::Schedule {
                    continue;
                }
                run.status = RunStatus::Skipped;
                run.skip_reason = Some(if left {
                    SkipReason::Preflight(LEFT_THE_HIVE.into())
                } else {
                    SkipReason::Paused
                });
                run.read = true;
                run.finished_at = Some(now);
                let _ = self.inner.store.save_run(&run);
                continue;
            }
            if live_by.get(&a.id).copied().unwrap_or(0) >= a.policy.max_concurrent {
                continue;
            }
            if live_total >= max {
                break;
            }
            // Outside text waits until the session it messages is idle: a
            // steer would put it into the live turn, which the person's own
            // turn started unheld (review F2-4). The loop runs again when a
            // session changes.
            if a.action.kind == ActionKind::MessageChat
                && holds_message_run(&a)
                && a.action.chat.as_deref().is_some_and(|chat| self.chat_working(chat))
            {
                continue;
            }
            if let Some(watcher) = &a.watcher {
                let sent = self.send_watcher(&a, watcher, &mut run, &payload, now).await;
                if let Err(err) = &sent {
                    run.status = RunStatus::Failed;
                    run.error = Some(err.clone());
                    run.finished_at = Some(now);
                }
                let _ = self.inner.store.save_run(&run);
                // Once, sent or not: it has nobody left to tell.
                if let Err(error) = self.delete(&a.id) {
                    tracing::warn!(automation = %a.id, %error, "couldn't remove a fired watcher");
                }
                continue;
            }
            match self.start_run(&a, &mut run, payload, now).await {
                Ok(()) => {
                    live_total += 1;
                    *live_by.entry(a.id.clone()).or_default() += 1;
                }
                Err(err) => {
                    run.status = RunStatus::Failed;
                    run.error = Some(err.clone());
                    run.finished_at = Some(now);
                    let _ = self.inner.store.save_run(&run);
                    self.count_failure(&a, &err);
                }
            }
        }
    }

    async fn start_run(
        &self,
        a: &Automation,
        run: &mut AutomationRun,
        mut payload: RunPayload,
        now: DateTime<Utc>,
    ) -> Result<(), String> {
        let project = self
            .inner
            .host
            .project(&a.project_id)
            .ok_or("The project is missing on this device")?;
        let prompt = match &a.prompt_file {
            Some(file) => match read_prompt_file(&project.path, file) {
                Ok(file) => file.prompt,
                Err(_) => a.action.prompt.clone(),
            },
            None => a.action.prompt.clone(),
        };
        let mut vars = Vars::default();
        vars.set("project.name", &project.name);
        vars.set("run.id", &run.id);
        vars.set(
            "run.scheduledFor",
            run.trigger
                .scheduled_for
                .map(|t| t.to_rfc3339())
                .unwrap_or_default(),
        );
        vars.set("run.isCatchUp", run.trigger.catch_up.to_string());
        if let Some(summary) = self
            .inner
            .store
            .runs_for(&a.id, 50)
            .unwrap_or_default()
            .into_iter()
            .find_map(|r| (r.id != run.id).then_some(r.summary).flatten())
        {
            vars.set("lastRun.summary", summary);
        }
        vars.extend(&Vars::from_json(&payload.vars));
        let mut event = EventData::from_json(&payload.event);
        if a.memory {
            let memory = self.inner.store.memory(&a.id).unwrap_or_default();
            event.push(
                "Notes from earlier runs (MEMORY.md; update them with the update_automation_memory tool)",
                if memory.trim().is_empty() { "(none yet)" } else { memory.as_str() },
            );
        }
        let catch_up = run
            .trigger
            .scheduled_for
            .filter(|_| run.trigger.catch_up)
            .map(|at| {
                at.with_timezone(&self.tz_of(a))
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            });
        let text = template::compose(
            &template::Preamble {
                automation: &a.name,
                trigger: &run.trigger.label,
                catch_up: catch_up.as_deref(),
                tools: &a.tools.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            },
            a.action.harness,
            a.action.skill.as_deref(),
            &prompt,
            &vars,
            &event,
        );
        match a.action.kind {
            ActionKind::NewChat => {
                let chat_id = uuid::Uuid::new_v4().to_string();
                let base = if a.action.checkout == CheckoutMode::Worktree {
                    if let Some(fetch) = &payload.fetch {
                        let _ = proc::run(
                            "git",
                            &["fetch", "--quiet", "origin", fetch],
                            Some(&project.path),
                            Duration::from_secs(120),
                        )
                        .await;
                    }
                    Some(payload.base_ref.clone().unwrap_or_else(|| "HEAD".into()))
                } else {
                    None
                };
                payload.base_sha = proc::run(
                    "git",
                    &[
                        "rev-parse",
                        "--verify",
                        &format!("{}^{{commit}}", base.as_deref().unwrap_or("HEAD")),
                    ],
                    Some(&project.path),
                    Duration::from_secs(20),
                )
                .await
                .ok()
                .map(|s| s.trim().to_string());
                payload.own_worktree = base.is_some();
                let title: String = format!("{}: {}", a.name, run.trigger.label)
                    .chars()
                    .take(80)
                    .collect();
                let plan = self.level_plan(a)?;
                if let LevelPlan::Unheld {
                    level,
                    runs: UnheldRuns::NeedsChoice,
                } = plan
                {
                    return Err(self.choice_error(a, level));
                }
                let unheld = unheld::runs_unheld(plan);
                self.go_live(run, &chat_id, now, !unheld);
                // Every later turn in the chat stays at this level (AG-9),
                // when its agent can hold it.
                let level = if unheld {
                    SandboxLevel::DangerFullAccess
                } else {
                    a.action.effective_sandbox()
                };
                if level != SandboxLevel::DangerFullAccess {
                    self.inner.host.hold_chat(&chat_id, level);
                }
                let started = self
                    .inner
                    .host
                    .start_chat(StartChat {
                        chat_id: chat_id.clone(),
                        project,
                        title,
                        config: ChatConfig {
                            account: None,
                            harness: a.action.harness,
                            model: a.action.model.clone(),
                            reasoning: a.action.reasoning,
                            model_options: Default::default(),
                            sandbox: level,
                        },
                        prompt: text,
                        auto_approve: a.action.effective_auto_approve(),
                        // Worktrees start from the resolved commit, so a
                        // branch moving under the queue doesn't matter.
                        worktree_base: base.map(|b| payload.base_sha.clone().unwrap_or(b)),
                        unheld: unheld::decision(plan),
                    })
                    .await;
                if let Err(err) = started {
                    self.drop_live(&chat_id);
                    return Err(err);
                }
            }
            ActionKind::MessageChat => {
                let chat_id = a.action.chat.clone().unwrap_or_default();
                // The session's agent or level may have changed since the
                // automation was saved (AG-5).
                let plan = match self.inner.host.chat(&chat_id) {
                    Some(chat) if !chat.archived => self.level_plan(a),
                    _ => Err("The chat this automation messages is archived or gone".to_string()),
                };
                let plan = match plan {
                    Ok(LevelPlan::Unheld {
                        level,
                        runs: UnheldRuns::NeedsChoice,
                    }) => return Err(self.choice_error(a, level)),
                    Ok(plan) => plan,
                    Err(error) => {
                        let _ = self
                            .inner
                            .store
                            .update_state(&a.id, |s| s.paused_error = Some(error.clone()));
                        return Err(error);
                    }
                };
                let outside = holds_message_run(a);
                let held = outside && !unheld::runs_unheld(plan);
                self.go_live(run, &chat_id, now, held);
                match self
                    .inner
                    .host
                    // Outside text never steers into a live turn (F2-4).
                    .send_to_chat(
                        &chat_id,
                        &text,
                        a.action.effective_auto_approve(),
                        !outside,
                        unheld::decision(plan),
                    )
                    .await
                {
                    Ok(baseline) => payload.baseline_turn = baseline,
                    Err(err) => {
                        self.drop_live(&chat_id);
                        return Err(err);
                    }
                }
            }
        }
        let _ = self.inner.store.save_payload(&run.id, &payload);
        self.inner.store.save_run(run).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Whether a run of `a` that was going in `chat` when the engine stopped
    /// is held: its chat started with Full access where nothing could hold
    /// it, or the person's choice covers the message, otherwise.
    fn held_when_restored(&self, a: &Automation, chat: &str) -> bool {
        match a.action.kind {
            ActionKind::NewChat => !self.inner.host.chat(chat).is_some_and(|chat| {
                !chat.held && chat.sandbox == Some(SandboxLevel::DangerFullAccess)
            }),
            ActionKind::MessageChat => {
                holds_message_run(a) && !self.level_plan(a).is_ok_and(unheld::runs_unheld)
            }
        }
    }

    /// Whether `chat_id`'s session is in a turn now.
    fn chat_working(&self, chat_id: &str) -> bool {
        self.inner.host.sessions().is_some_and(|rx| {
            rx.borrow().iter().any(|s| {
                s.chat_id == chat_id
                    && matches!(s.status, SessionStatus::Working | SessionStatus::AwaitingInput)
            })
        })
    }

    fn go_live(&self, run: &mut AutomationRun, chat_id: &str, now: DateTime<Utc>, held: bool) {
        run.status = RunStatus::Running;
        run.chat_id = Some(chat_id.to_string());
        run.started_at = Some(now);
        mark_automation_chat(chat_id, true);
        if held {
            lock(&HELD_LIVE).insert(chat_id.to_string());
        }
        lock(&self.inner.live).insert(
            chat_id.to_string(),
            Live {
                run_id: run.id.clone(),
                since: now,
                saw_activity: false,
                restored: false,
            },
        );
    }

    fn drop_live(&self, chat_id: &str) {
        lock(&self.inner.live).remove(chat_id);
        mark_automation_chat(chat_id, false);
        lock(&HELD_LIVE).remove(chat_id);
    }

    /// Sessions changed: follow every live run.
    pub(crate) async fn observe(&self, sessions: &[Session]) {
        let live: Vec<(String, Live)> = lock(&self.inner.live)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (chat_id, entry) in live {
            let Some(session) = sessions.iter().find(|s| s.chat_id == chat_id) else {
                continue;
            };
            let Ok(Some((mut run, payload))) = self.inner.store.run(&entry.run_id) else {
                self.drop_live(&chat_id);
                continue;
            };
            let started = run.started_at.unwrap_or(entry.since);
            let active = matches!(
                session.status,
                SessionStatus::Working | SessionStatus::AwaitingInput
            );
            if active && let Some(e) = lock(&self.inner.live).get_mut(&chat_id) {
                e.saw_activity = true;
            }
            // The turn this run started ended.
            let ended = session
                .last_turn_outcome
                .filter(|o| o.finished_at >= started - TimeDelta::seconds(1))
                .filter(|_| !active);
            if let Some(outcome) = ended {
                let status = match outcome.status {
                    halterio_proto::DoneStatus::Completed => RunStatus::Settled,
                    halterio_proto::DoneStatus::Interrupted if payload.timing_out => {
                        RunStatus::TimedOut
                    }
                    halterio_proto::DoneStatus::Interrupted => RunStatus::Cancelled,
                    halterio_proto::DoneStatus::Errored => RunStatus::Failed,
                };
                let error =
                    (status == RunStatus::Failed).then(|| "The agent's run failed".to_string());
                self.finish(&run.id, status, error).await;
                continue;
            }
            if !active
                && session.last_completed_turn.is_some()
                && session.last_completed_turn != payload.baseline_turn
                && entry.saw_activity
            {
                self.finish(&run.id, RunStatus::Settled, None).await;
                continue;
            }
            if session.status == SessionStatus::Errored && entry.saw_activity {
                self.finish(
                    &run.id,
                    RunStatus::Failed,
                    Some("The agent's run failed".into()),
                )
                .await;
                continue;
            }
            let next = match session.status {
                SessionStatus::AwaitingInput => RunStatus::AwaitingInput,
                SessionStatus::Working => RunStatus::Running,
                _ => run.status,
            };
            if next != run.status {
                run.status = next;
                let _ = self.inner.store.save_run(&run);
                if next == RunStatus::AwaitingInput
                    && let Some(a) = self.inner.store.automation(&run.automation_id)
                {
                    // Always notifies: an unanswered prompt stalls the run.
                    self.inner
                        .host
                        .notify(&a.name, "Waiting on your input", Some(&chat_id));
                }
                self.publish();
            }
        }
    }

    /// Timeouts and runs that never started.
    async fn check_live(&self, now: DateTime<Utc>) {
        let live: Vec<(String, Live)> = lock(&self.inner.live)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (chat_id, entry) in live {
            let Ok(Some((run, mut payload))) = self.inner.store.run(&entry.run_id) else {
                self.drop_live(&chat_id);
                continue;
            };
            if !run.status.is_live() {
                self.drop_live(&chat_id);
                continue;
            }
            let Some(a) = self.inner.store.automation(&run.automation_id) else {
                self.finish(
                    &run.id,
                    RunStatus::Cancelled,
                    Some("The automation was deleted".into()),
                )
                .await;
                continue;
            };
            if !entry.saw_activity && now - entry.since > NEVER_STARTED {
                let error = if entry.restored {
                    "Halterio restarted during the run"
                } else {
                    "The run never started"
                };
                self.finish(&run.id, RunStatus::Failed, Some(error.into()))
                    .await;
                continue;
            }
            let started = run.started_at.unwrap_or(entry.since);
            let deadline = started + TimeDelta::minutes(i64::from(a.policy.timeout_minutes));
            // A run waiting for input is not interrupted.
            if run.status != RunStatus::Running || now < deadline {
                continue;
            }
            if !payload.timing_out {
                payload.timing_out = true;
                let _ = self.inner.store.save_payload(&run.id, &payload);
                self.inner.host.interrupt(&chat_id).await;
            } else if now > deadline + TIMEOUT_GRACE {
                self.finish(&run.id, RunStatus::TimedOut, None).await;
            }
        }
    }

    /// A run ended: outcome, diff, inbox, archive, failures, banners.
    async fn finish(&self, run_id: &str, status: RunStatus, error: Option<String>) {
        let now = self.now();
        let _gate = self.inner.gate.lock().await;
        let Ok(Some((mut run, payload))) = self.inner.store.run(run_id) else {
            return;
        };
        if let Some(chat) = &run.chat_id {
            self.drop_live(chat);
        }
        if run.status.is_finished() {
            return;
        }
        run.status = status;
        run.finished_at = Some(now);
        if error.is_some() {
            run.error = error;
        }
        if run.status == RunStatus::TimedOut {
            run.error
                .get_or_insert_with(|| "Stopped after the time limit".into());
        }
        let Some(a) = self.inner.store.automation(&run.automation_id) else {
            let _ = self.inner.store.save_run(&run);
            return;
        };
        if let Some(chat) = run.chat_id.as_deref().and_then(|c| self.inner.host.chat(c)) {
            run.branch = chat.branch.clone();
            if let (Some(cwd), Some(base)) = (chat.cwd.as_deref(), payload.base_sha.as_deref()) {
                run.diff_stat = diff_stat(Path::new(cwd), base).await;
            }
        }
        let mut payload = payload;
        if run.chat_id.is_some()
            && let Some(cwd) = run
                .chat_id
                .as_deref()
                .and_then(|c| self.inner.host.chat(c))
                .and_then(|c| c.cwd)
        {
            payload.cwd = Some(cwd);
            let _ = self.inner.store.save_payload(&run.id, &payload);
        }
        match run.status {
            RunStatus::Settled => {
                run.outcome.get_or_insert(Outcome::Unknown);
                self.file_settled(&a, &mut run, &payload).await;
            }
            RunStatus::Failed | RunStatus::TimedOut => {
                let message = run.error.clone().unwrap_or_else(|| "The run failed".into());
                self.count_failure(&a, &message);
                if matches!(a.delivery.notify, NotifyMode::Always) {
                    self.inner
                        .host
                        .notify(&a.name, &run.headline(), run.chat_id.as_deref());
                }
            }
            _ => {}
        }
        let _ = self.inner.store.save_run(&run);
        let _ = self.inner.store.prune(&a.id, now);
        drop(_gate);
        self.start_followers(&a, &run, &payload).await;
        self.publish();
        self.poke();
    }

    /// A settled run starts the automations that follow its automation
    /// with this outcome (IM34). Outside the gate: `fire` takes it.
    async fn start_followers(
        &self,
        upstream: &Automation,
        run: &AutomationRun,
        payload: &RunPayload,
    ) {
        let (RunStatus::Settled, Some(outcome)) = (run.status, run.outcome) else {
            return;
        };
        let depth = chain::depth_of(&payload.vars) + 1;
        let now = self.now();
        for a in self.active() {
            if !chain::upstreams(&a).any(|t| chain::wants(t, &upstream.id, outcome)) {
                continue;
            }
            // The first run is depth 0: depth 5 would be a sixth automation.
            if depth >= halterio_proto::automations::MAX_CHAIN_DEPTH {
                tracing::warn!(automation = %a.id, depth, "automation chain too deep; not started");
                continue;
            }
            let (vars, event) = chain::upstream_data(upstream, run, outcome, depth);
            let fire = Fire {
                trigger: RunTrigger {
                    kind: TriggerKind::Automation,
                    event_id: Some(format!("automation:{}", run.id)),
                    scheduled_for: None,
                    fired_at: now,
                    catch_up: false,
                    label: format!("After {}: {}", upstream.name, outcome.label())
                        .chars()
                        .take(80)
                        .collect(),
                },
                vars,
                event,
                base_ref: None,
                watch_ref: None,
                fetch: None,
                also_claims: Vec::new(),
                manual: false,
            };
            if let Err(err) = self.fire(&a, fire).await {
                tracing::warn!(automation = %a.id, error = %err, "chained run failed to fire");
            }
        }
    }

    /// File a settled run: success bookkeeping, auto-archive, banners. Also
    /// used when the report arrives after the chat settled.
    async fn file_settled(&self, a: &Automation, run: &mut AutomationRun, payload: &RunPayload) {
        let outcome = run.outcome.unwrap_or(Outcome::Unknown);
        if outcome == Outcome::Failed {
            self.count_failure(
                a,
                run.summary
                    .as_deref()
                    .unwrap_or("The agent reported a failure"),
            );
        } else {
            let _ = self.inner.store.update_state(&a.id, |s| {
                s.consecutive_failures = 0;
                if let Some((r, sha)) = &payload.seen {
                    s.seen_shas.insert(r.clone(), sha.clone());
                }
            });
            self.maybe_check_stop(a, run, payload);
        }
        let clean = run.diff_stat.is_none_or(|d| d.is_empty());
        if outcome == Outcome::NoAction && a.delivery.auto_archive_no_action && clean {
            run.read = true;
            run.archived = true;
            // A message_chat target is the person's own chat: never archived.
            if a.action.kind == ActionKind::NewChat
                && let Some(chat) = &run.chat_id
            {
                self.inner.host.archive_chat(chat);
                if payload.own_worktree
                    && let (Some(cwd), Some(project)) = (
                        payload.cwd.as_deref(),
                        self.inner.host.project(&a.project_id),
                    )
                {
                    self.cleanup_worktree(
                        &project.path,
                        Path::new(cwd),
                        payload.base_sha.as_deref(),
                    )
                    .await;
                }
            }
        }
        let notify = match a.delivery.notify {
            NotifyMode::Never => false,
            NotifyMode::Always => true,
            NotifyMode::Findings => outcome.is_finding() && outcome != Outcome::Failed,
            NotifyMode::Success => matches!(outcome, Outcome::Done | Outcome::NoAction),
            NotifyMode::Failure => false,
        };
        if notify {
            let body = run
                .summary
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| run.headline());
            self.inner
                .host
                .notify(&a.name, &truncate(&body, 240), run.chat_id.as_deref());
        }
    }

    /// O6's guards: never a dirty worktree, never unmerged commits, and
    /// only a worktree the run made.
    async fn cleanup_worktree(&self, repo: &Path, worktree: &Path, base: Option<&str>) {
        if same_path(repo, worktree) {
            return;
        }
        let dirty = proc::run(
            "git",
            &["status", "--porcelain"],
            Some(worktree),
            Duration::from_secs(30),
        )
        .await
        .map(|s| !s.trim().is_empty())
        .unwrap_or(true);
        let ahead = match base {
            Some(base) => proc::run(
                "git",
                &["rev-list", "--count", &format!("{base}..HEAD")],
                Some(worktree),
                Duration::from_secs(30),
            )
            .await
            .map(|s| s.trim() != "0")
            .unwrap_or(true),
            None => true,
        };
        if dirty || ahead {
            tracing::info!(worktree = %worktree.display(), "automation worktree kept: it has changes");
            return;
        }
        if let Err(err) = self.inner.host.remove_worktree(repo, worktree).await {
            tracing::warn!(worktree = %worktree.display(), error = %err, "removing an automation worktree failed");
        }
    }

    /// Failure backoff: notify on the 1st, 3rd, 9th and 27th failure in a row;
    /// pause after 5 with an Error state that names the last error.
    fn count_failure(&self, a: &Automation, error: &str) {
        let mut count = 0;
        let _ = self.inner.store.update_state(&a.id, |s| {
            s.consecutive_failures += 1;
            count = s.consecutive_failures;
            if count >= PAUSE_AFTER && s.paused_error.is_none() {
                s.paused_error = Some(format!(
                    "Paused after {count} failures in a row. Last error: {}",
                    truncate(error, 300)
                ));
            }
        });
        let allowed = !matches!(a.delivery.notify, NotifyMode::Never | NotifyMode::Success);
        if allowed && NOTIFY_FAILURES.contains(&count) {
            let body = if count == 1 {
                format!("Run failed: {}", truncate(error, 200))
            } else {
                format!("{count} runs in a row failed: {}", truncate(error, 200))
            };
            self.inner.host.notify(&a.name, &body, None);
        }
        if count == PAUSE_AFTER {
            self.inner.host.notify(
                &a.name,
                &format!(
                    "Paused after {PAUSE_AFTER} failed runs. Turn it on again once it's fixed."
                ),
                None,
            );
        }
    }

    // ---- triggers -------------------------------------------------------------

    async fn on_trigger_event(&self, event: triggers::TriggerEvent) {
        let now = self.now();
        match event {
            triggers::TriggerEvent::Git { repo, hits } => {
                for a in self.active() {
                    let Some(project) = self.inner.host.project(&a.project_id) else {
                        continue;
                    };
                    if !same_path(&project.path, &repo) {
                        continue;
                    }
                    for trigger in &a.triggers {
                        let Trigger::Git(g) = trigger else { continue };
                        for hit in &hits {
                            if !git_matches(g, hit) {
                                continue;
                            }
                            let mut vars = Vars::default();
                            vars.set("branch", &hit.name);
                            vars.set("sha", &hit.sha);
                            vars.set("ref", &hit.refname);
                            let label = match hit.event {
                                GitEvent::BranchUpdated => {
                                    format!(
                                        "{} updated ({})",
                                        hit.name,
                                        triggers::short_sha(&hit.sha)
                                    )
                                }
                                GitEvent::TagCreated => format!("tag {} created", hit.name),
                            };
                            let fire = Fire {
                                trigger: RunTrigger {
                                    kind: TriggerKind::Git,
                                    event_id: Some(format!("git:{}:{}", hit.refname, hit.sha)),
                                    scheduled_for: None,
                                    fired_at: now,
                                    catch_up: false,
                                    label,
                                },
                                vars,
                                event: EventData::default(),
                                base_ref: Some(hit.sha.clone()),
                                watch_ref: Some(hit.refname.clone()),
                                fetch: None,
                                also_claims: Vec::new(),
                                manual: false,
                            };
                            if let Err(err) = self.fire(&a, fire).await {
                                tracing::warn!(automation = %a.id, error = %err, "git-triggered run failed to fire");
                            }
                        }
                    }
                }
            }
            triggers::TriggerEvent::Linear { issues } => {
                for a in self.active() {
                    for trigger in &a.triggers {
                        let Trigger::Linear(l) = trigger else {
                            continue;
                        };
                        for issue in issues.iter().filter(|i| linear::matches(l, i)) {
                            let mut vars = Vars::default();
                            vars.set("issue.identifier", &issue.identifier);
                            vars.set("issue.title", &issue.title);
                            vars.set("issue.url", &issue.url);
                            vars.set("issue.team", &issue.team_name);
                            vars.set("issue.teamKey", &issue.team_key);
                            vars.set(
                                "issue.project",
                                issue.project.as_deref().unwrap_or_default(),
                            );
                            vars.set(
                                "issue.priority",
                                issue.priority.as_deref().unwrap_or_default(),
                            );
                            vars.set("issue.labels", issue.labels.join(", "));
                            let mut event = EventData::default();
                            event.push(
                                format!("Linear issue {} title", issue.identifier),
                                &issue.title,
                            );
                            event.push("Issue description", &issue.description);
                            if let Some(creator) = &issue.creator {
                                event.push("Created by", creator);
                            }
                            let fire = Fire {
                                trigger: RunTrigger {
                                    kind: TriggerKind::Linear,
                                    event_id: Some(format!("linear:{}", issue.id)),
                                    scheduled_for: None,
                                    fired_at: now,
                                    catch_up: false,
                                    label: format!("{}: {}", issue.identifier, issue.title)
                                        .chars()
                                        .take(80)
                                        .collect(),
                                },
                                vars,
                                event,
                                base_ref: None,
                                watch_ref: None,
                                fetch: None,
                                also_claims: Vec::new(),
                                manual: false,
                            };
                            if let Err(err) = self.fire(&a, fire).await {
                                tracing::warn!(automation = %a.id, error = %err, "Linear-triggered run failed to fire");
                            }
                        }
                    }
                }
            }
            triggers::TriggerEvent::Folder { folder, hits } => {
                for a in self.active() {
                    for trigger in &a.triggers {
                        let Trigger::Folder(f) = trigger else {
                            continue;
                        };
                        if folder::resolve(&f.path).ok().as_deref() != Some(folder.as_path()) {
                            continue;
                        }
                        for hit in hits.iter().filter(|h| folder::matches(f, &folder, h)) {
                            let path = hit.path.to_string_lossy();
                            let mut vars = Vars::default();
                            vars.set("file.path", &path);
                            vars.set("file.name", &hit.name);
                            // The path only: the content is the agent's to read, as data.
                            let mut event = EventData::default();
                            event.push("New file (its path)", &path);
                            let fire = Fire {
                                trigger: RunTrigger {
                                    kind: TriggerKind::Folder,
                                    event_id: Some(hit.event_id()),
                                    scheduled_for: None,
                                    fired_at: now,
                                    catch_up: false,
                                    label: format!("{} added", hit.name).chars().take(80).collect(),
                                },
                                vars,
                                event,
                                base_ref: None,
                                watch_ref: None,
                                fetch: None,
                                also_claims: Vec::new(),
                                manual: false,
                            };
                            if let Err(err) = self.fire(&a, fire).await {
                                tracing::warn!(automation = %a.id, error = %err, "folder-triggered run failed to fire");
                            }
                        }
                    }
                }
            }
            triggers::TriggerEvent::Pr { repo, prs, me } => {
                for a in self.active() {
                    let Some(project) = self.inner.host.project(&a.project_id) else {
                        continue;
                    };
                    if self.repo_of(&project).await.as_deref() != Some(repo.as_str()) {
                        continue;
                    }
                    for trigger in &a.triggers {
                        let Trigger::Pr(p) = trigger else { continue };
                        for (pr, hits) in &prs {
                            if !filters::all_match(&p.filters, pr, me.as_deref()) {
                                continue;
                            }
                            let prefix = p.command_prefix.clone().unwrap_or_else(|| {
                                halterio_proto::automations::DEFAULT_COMMAND_PREFIX.into()
                            });
                            let wanted: Vec<triggers::PrHit> =
                                hits.iter()
                                    .filter(|h| p.events.contains(&h.event))
                                    .filter(|h| match h.event {
                                        PrEvent::CommentCommand => {
                                            h.text.as_deref().is_some_and(|t| {
                                                t.trim_start().starts_with(&prefix)
                                            }) && !webhook::crew_wrote(&prefix, h.text.as_deref())
                                                && (p.allows_untrusted_authors()
                                                || h.actor_association.as_deref().is_some_and(
                                                    |assoc| {
                                                        TRUSTED_AUTHOR_ASSOCIATIONS
                                                            .iter()
                                                            .any(|t| t.eq_ignore_ascii_case(assoc))
                                                    },
                                                ))
                                        }
                                        // CI events only for open PRs.
                                        PrEvent::CiFailed | PrEvent::CiPassed => pr.open,
                                        _ => true,
                                    })
                                    .filter(|h| {
                                        !self
                                            .inner
                                            .store
                                            .has_event(&a.id, &h.event_id)
                                            .unwrap_or(true)
                                    })
                                    .cloned()
                                    .collect();
                            if wanted.is_empty() {
                                continue;
                            }
                            let window = p
                                .coalesce_seconds
                                .map(|s| TimeDelta::seconds(i64::from(s)))
                                .unwrap_or_else(|| {
                                    TimeDelta::from_std(triggers::DEFAULT_COALESCE)
                                        .unwrap_or_default()
                                });
                            let mut pending = lock(&self.inner.coalescing);
                            let entry =
                                pending.entry((a.id.clone(), pr.number)).or_insert_with(|| {
                                    Coalescing {
                                        automation_id: a.id.clone(),
                                        repo: repo.clone(),
                                        pr: pr.clone(),
                                        hits: Vec::new(),
                                        due: now + window,
                                    }
                                });
                            entry.pr = pr.clone();
                            for hit in wanted {
                                if !entry.hits.iter().any(|h| h.event_id == hit.event_id) {
                                    entry.hits.push(hit);
                                }
                            }
                        }
                    }
                }
                self.poke();
            }
        }
    }

    async fn flush_coalesced(&self, now: DateTime<Utc>) {
        let due: Vec<Coalescing> = {
            let mut pending = lock(&self.inner.coalescing);
            let keys: Vec<(String, u64)> = pending
                .iter()
                .filter(|(_, c)| c.due <= now)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| pending.remove(&k))
                .collect()
        };
        for c in due {
            let Some(a) = self.inner.store.automation(&c.automation_id) else {
                continue;
            };
            let pr = &c.pr;
            let mut vars = Vars::default();
            vars.set("pr.number", pr.number.to_string());
            vars.set("pr.title", &pr.title);
            vars.set("pr.url", &pr.url);
            vars.set("pr.base", &pr.base);
            vars.set("pr.head", &pr.head);
            vars.set("pr.author", &pr.author);
            vars.set("pr.headSha", &pr.head_sha);
            vars.set("branch", &pr.head);
            vars.set("repo", &c.repo);
            let mut event = EventData::default();
            event.push(format!("Pull request #{} title", pr.number), &pr.title);
            event.push("Pull request description", &pr.body);
            let mut details = Vec::new();
            for hit in &c.hits {
                details.push(hit.detail.clone());
                if let Some(text) = &hit.text {
                    event.push(
                        format!(
                            "{} by {}",
                            hit.event.label(),
                            hit.actor.as_deref().unwrap_or("someone")
                        ),
                        text,
                    );
                }
            }
            if let Some(ci) = &pr.ci
                && !ci.failing.is_empty()
            {
                event.push("Failing checks", ci.failing.join("\n"));
            }
            details.dedup();
            let last = c.hits.last().map(|h| h.event_id.clone());
            let fire = Fire {
                trigger: RunTrigger {
                    kind: TriggerKind::Pr,
                    event_id: last,
                    scheduled_for: None,
                    fired_at: now,
                    catch_up: false,
                    label: format!("PR #{}: {}", pr.number, details.join(", ")),
                },
                vars,
                event,
                base_ref: Some(pr.head_sha.clone()).filter(|s| !s.is_empty()),
                watch_ref: None,
                fetch: pr.open.then(|| format!("pull/{}/head", pr.number)),
                also_claims: c.hits.iter().map(|h| h.event_id.clone()).collect(),
                manual: false,
            };
            if let Err(err) = self.fire(&a, fire).await {
                tracing::warn!(automation = %a.id, error = %err, "PR-triggered run failed to fire");
            }
        }
    }

    // ---- the snapshot -------------------------------------------------------

    fn publish(&self) {
        let snapshot = self.build_snapshot(self.now());
        self.inner.snapshot.send_if_modified(|current| {
            if *current == snapshot {
                false
            } else {
                *current = snapshot;
                true
            }
        });
    }

    fn build_snapshot(&self, now: DateTime<Utc>) -> AutomationsSnapshot {
        let (automations, state, pending, settings) = self.inner.store.read(|d| {
            (
                d.automations.clone(),
                d.state.clone(),
                d.pending.clone(),
                d.settings.clone(),
            )
        });
        let recent = self
            .inner
            .store
            .recent_runs(now - TimeDelta::days(ACTIVITY_DAYS), 5000)
            .unwrap_or_default();
        let today = now.with_timezone(&chrono::Local).date_naive();
        let levels = self.inner.host.level_support();
        let mut views = Vec::new();
        for a in automations {
            let runs: Vec<&AutomationRun> =
                recent.iter().filter(|r| r.automation_id == a.id).collect();
            let mut activity = vec![DayActivity::default(); ACTIVITY_DAYS as usize];
            for r in &runs {
                let day = r.created_at.with_timezone(&chrono::Local).date_naive();
                let age = (today - day).num_days();
                if !(0..ACTIVITY_DAYS).contains(&age) {
                    continue;
                }
                let slot = &mut activity[(ACTIVITY_DAYS - 1 - age) as usize];
                match r.status {
                    RunStatus::Skipped => slot.skipped += 1,
                    RunStatus::Failed | RunStatus::TimedOut => {
                        slot.runs += 1;
                        slot.failures += 1;
                    }
                    _ => {
                        slot.runs += 1;
                        if r.outcome.is_some_and(|o| o.is_finding()) {
                            slot.findings += 1;
                        }
                    }
                }
            }
            let last_run = runs
                .iter()
                .find(|r| r.status != RunStatus::Skipped)
                .or_else(|| runs.first())
                .map(|r| (*r).clone())
                .or_else(|| {
                    self.inner
                        .store
                        .runs_for(&a.id, 1)
                        .ok()
                        .and_then(|mut r| r.pop())
                });
            let s: AutomationState = state.get(&a.id).cloned().unwrap_or_default();
            let unheld = self.unheld_level(&a, &levels, !s.agent_written);
            let waiting = unheld.as_ref().filter(|u| u.needs_choice());
            let active = a.enabled && s.paused_error.is_none() && waiting.is_none();
            views.push(AutomationView {
                next_run_at: if active { self.next_due(&a) } else { None },
                last_run,
                activity,
                error: waiting
                    .map(|u| u.waiting_text(&a))
                    .or_else(|| s.paused_error.clone()),
                consecutive_failures: s.consecutive_failures,
                running: runs.iter().filter(|r| r.status.is_live()).count() as u32,
                queued: runs
                    .iter()
                    .filter(|r| r.status == RunStatus::Queued)
                    .count() as u32,
                project_name: self.inner.host.project(&a.project_id).map(|p| p.name),
                stopped: s.stopped.clone().filter(|_| !a.enabled),
                webhook_calls: self.view_calls(&a),
                unheld,
                automation: {
                    let mut a = a;
                    self.mark_ready(&mut a);
                    a
                },
            });
        }
        let mut chats = BTreeMap::new();
        for r in &recent {
            if let Some(chat) = &r.chat_id {
                chats
                    .entry(chat.clone())
                    .or_insert_with(|| r.automation_id.clone());
            }
        }
        AutomationsSnapshot {
            automations: views,
            pending: pending
                .into_iter()
                .map(|mut p| {
                    p.unheld = self.unheld_level(&p.proposed, &levels, false);
                    p
                })
                .collect(),
            inbox: recent
                .iter()
                .filter(|r| r.in_inbox())
                .take(100)
                .cloned()
                .collect(),
            chats,
            max_concurrent_runs: settings.max_concurrent_runs,
            integrations: self
                .inner
                .store
                .integrations()
                .into_iter()
                .map(|(name, values)| {
                    let user = values.get(LINEAR_USER).cloned().unwrap_or_default();
                    (name, user)
                })
                .collect(),
            sign_in: vec![LINEAR_INTEGRATION.to_string()],
            webhooks: true,
            levels: Some(levels),
        }
    }
}

fn new_run(
    a: &Automation,
    trigger: RunTrigger,
    status: RunStatus,
    now: DateTime<Utc>,
) -> AutomationRun {
    AutomationRun {
        id: format!("run_{}", uuid::Uuid::new_v4().simple()),
        automation_id: a.id.clone(),
        trigger,
        status,
        skip_reason: None,
        outcome: None,
        summary: None,
        error: None,
        chat_id: None,
        branch: None,
        diff_stat: None,
        notes: Vec::new(),
        read: false,
        archived: false,
        created_at: now,
        started_at: None,
        finished_at: None,
    }
}

/// `run` is the one run of `a`'s one-time schedule. Firing it turns the
/// automation off at once (`run_schedules`), so the run must still go while
/// it waits in the queue.
fn is_its_one_time_run(a: &Automation, run: &AutomationRun) -> bool {
    run.trigger.kind == TriggerKind::Schedule
        && run.trigger.scheduled_for.is_some()
        && a.triggers.iter().any(|t| {
            matches!(t, Trigger::Schedule(s)
                if s.preset == SchedulePreset::Once && s.at == run.trigger.scheduled_for)
        })
}

fn schedule_trigger(
    at: DateTime<Utc>,
    now: DateTime<Utc>,
    catch_up: bool,
    label: String,
) -> RunTrigger {
    RunTrigger {
        kind: TriggerKind::Schedule,
        event_id: Some(format!("schedule:{}", at.to_rfc3339())),
        scheduled_for: Some(at),
        fired_at: now,
        catch_up,
        label: if label.is_empty() {
            "Schedule".into()
        } else {
            label
        },
    }
}

fn git_matches(g: &halterio_proto::automations::GitTrigger, hit: &triggers::GitHit) -> bool {
    if !g.events.contains(&hit.event) {
        return false;
    }
    match hit.kind {
        triggers::RefKind::Tag => {
            g.tags.is_empty() || g.tags.iter().any(|p| filters::glob(p, &hit.name))
        }
        triggers::RefKind::Local => {
            g.branches.is_empty() || g.branches.iter().any(|p| filters::glob(p, &hit.name))
        }
        // Remote-tracking refs only when a pattern names them.
        triggers::RefKind::Remote => g.branches.iter().any(|p| filters::glob(p, &hit.name)),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

/// Everything the run changed since `base`: commits and the working tree,
/// untracked files included.
async fn diff_stat(cwd: &Path, base: &str) -> Option<DiffStat> {
    let short = proc::run(
        "git",
        &["diff", "--shortstat", base],
        Some(cwd),
        Duration::from_secs(30),
    )
    .await
    .ok()?;
    let mut stat = parse_shortstat(&short);
    let untracked = proc::run(
        "git",
        &["ls-files", "--others", "--exclude-standard"],
        Some(cwd),
        Duration::from_secs(30),
    )
    .await
    .unwrap_or_default();
    stat.files += untracked.lines().filter(|l| !l.trim().is_empty()).count() as u32;
    Some(stat)
}

fn parse_shortstat(text: &str) -> DiffStat {
    let mut stat = DiffStat::default();
    for part in text.split(',') {
        let part = part.trim();
        let n: u32 = part
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        if part.contains("file") {
            stat.files = n;
        } else if part.contains("insertion") {
            stat.insertions = n;
        } else if part.contains("deletion") {
            stat.deletions = n;
        }
    }
    stat
}

/// `.halterio/automations/<slug>.md`: YAML front matter (`name`,
/// `description`) and the prompt as the body. Only the prompt comes from
/// the file; triggers, permissions and the harness never do.
fn read_prompt_file(project: &Path, rel: &str) -> Result<PromptFile, String> {
    let rel_path = Path::new(rel);
    let safe = rel.starts_with(PROMPT_DIR)
        && rel.ends_with(".md")
        && rel_path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !safe {
        return Err(format!("Prompt files live in {PROMPT_DIR}/ and end in .md"));
    }
    let path = project.join(rel_path);
    let meta = std::fs::metadata(&path).map_err(|_| format!("{rel} is missing"))?;
    if meta.len() > MAX_PROMPT_BYTES as u64 {
        return Err(format!("{rel} is too long"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let slug = rel_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (front, body) = split_front_matter(&text);
    let mut name = None;
    let mut description = None;
    for line in front.lines() {
        if let Some((key, value)) = line.split_once(':') {
            let value = value.trim().trim_matches(['"', '\'']).to_string();
            match key.trim() {
                "name" if !value.is_empty() => name = Some(value),
                "description" if !value.is_empty() => description = Some(value),
                _ => {}
            }
        }
    }
    Ok(PromptFile {
        path: rel.to_string(),
        name: name.unwrap_or(slug),
        description,
        prompt: body.trim().to_string(),
    })
}

fn split_front_matter(text: &str) -> (&str, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return ("", text);
    };
    match rest.find("\n---") {
        Some(end) => {
            let front = &rest[..end];
            let body = &rest[end + 4..];
            let body = body.strip_prefix('\r').unwrap_or(body);
            (front, body.strip_prefix('\n').unwrap_or(body))
        }
        None => ("", text),
    }
}

/// A run for a paused bug (H11) that waits in the queue for the resume
/// instead of skipping: an event that doesn't come again. A timer comes
/// again; a webhook call is given back to its sender.
fn waits_for_resume(run: &AutomationRun) -> bool {
    !matches!(
        run.trigger.kind,
        TriggerKind::Schedule | TriggerKind::Webhook | TriggerKind::Manual
    )
}

#[cfg(test)]
mod tests;
