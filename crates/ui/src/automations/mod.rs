//! The Automations page (docs/design/automations.md §4.12).
//!
//! - The overview: your automations as a table (trigger, status, tools),
//!   the inbox of runs with findings, changes agents proposed (approved with
//!   a diff), and a gallery of templates by category.
//! - One page per automation, new or saved ([`editor`]): triggers, agent
//!   instructions, tools (MCP servers and memory), and its run history.
//!
//! Automations belong to the device that runs them: the page shows this
//! device's engine (`WatchAutomations`), or, picked next to the title, one
//! of the person's Cloud computers ([`device`]).
//! - Saved launches (IM49): an automation on a keyboard shortcut
//!   ([`launch_slots`]).
//! - A bug's timers (H8): an automation that messages a session, and the
//!   calls a bug's Overview opens the page with ([`message`]).
//! - A webhook trigger (H15): its row in the editor (`editor::webhook`)
//!   and the calls it received ([`webhook_calls`]).

pub mod launch_slots;
mod device;
mod editor;
pub(crate) use editor::local_tz;
pub(crate) use editor::worktree_presets;
pub(crate) mod glyphs;
mod message;
mod overview;
mod stopped;
mod unheld;
mod webhook_calls;

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, SharedString, Task, Window, div, prelude::*, px,
};
use halterio_proto::automations::{
    Automation, AutomationRun, AutomationView, AutomationsSnapshot, Outcome, PreflightReport,
    RunStatus, template,
};
use halterio_proto::{HarnessId, Model};
use halterio_rpc::{RpcError, methods};

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

pub use editor::harness_label;
use editor::{Draft, Selects};

/// What the page asks the shell to do.
pub enum AutomationsPageEvent {
    OpenChat(String),
    /// "Create with agent": a new session with a starter prompt.
    CreateWithAgent {
        project: Option<String>,
        prompt: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Yours,
    Inbox,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Overview,
    Automation,
}

pub struct AutomationsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    /// The shown device's snapshot.
    snapshot: Option<AutomationsSnapshot>,
    /// This device's, always watched: the sidebar's inbox count and glyphs.
    local: Option<AutomationsSnapshot>,
    /// The Cloud computer the page shows (its device id); `None`: this one.
    target: Option<String>,
    device_select: widgets::SelectState,
    /// Why the Cloud computer's automations can't be read (still retrying).
    target_error: Option<String>,
    target_task: Option<Task<()>>,
    unsupported: bool,
    tab: Tab,
    view: View,
    /// The gallery's category.
    category: &'static str,
    /// The open automation (or the one being created).
    draft: Option<Draft>,
    selects: Selects,
    runs: Vec<AutomationRun>,
    runs_for: Option<String>,
    memory: Entity<ComposerInput>,
    memory_for: Option<String>,
    models: HashMap<HarnessId, Vec<Model>>,
    models_loading: Option<HarnessId>,
    /// The accounts in use `models` was loaded for ([`Self::follow_accounts`]).
    models_accounts: Option<Vec<(HarnessId, String)>>,
    /// Linear's teams and projects, for the Linear trigger's pickers.
    linear: Option<LinearCatalog>,
    linear_loading: bool,
    linear_connecting: bool,
    /// "Connect with Linear" is waiting for the browser.
    linear_waiting: bool,
    linear_use_key: bool,
    linear_key: Entity<ComposerInput>,
    linear_task: Option<Task<()>>,
    error: Option<String>,
    notice: Option<String>,
    fixture: bool,
    watch_task: Option<Task<()>>,
    request: Option<Task<()>>,
    runs_task: Option<Task<()>>,
    models_task: Option<Task<()>>,
    /// The automation a bug's Overview asked to open, until the shown
    /// device's snapshot has it (H8, `message`).
    opening: Option<String>,
    /// The message placeholder last set, by its input (H8, `message`).
    message_placeholder: Option<(gpui::EntityId, String)>,
    /// H15: the webhook row's confirmations and its one-time key.
    webhook: editor::webhook::WebhookUi,
    _memory_events: gpui::Subscription,
    _accounts: gpui::Subscription,
}

impl EventEmitter<AutomationsPageEvent> for AutomationsPage {}

impl AutomationsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let memory = cx.new(|cx| ComposerInput::new("Notes for the next run", cx));
        let memory_events = cx.subscribe(&memory, |_: &mut Self, _, _: &ComposerInputEvent, cx| {
            cx.notify()
        });
        let linear_key =
            cx.new(|cx| ComposerInput::new("Linear API key (lin_api_…)", cx).with_single_line());
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            snapshot: None,
            local: None,
            target: None,
            device_select: widgets::SelectState::default(),
            target_error: None,
            target_task: None,
            unsupported: false,
            tab: Tab::Yours,
            view: View::Overview,
            category: "popular",
            draft: None,
            selects: Selects::default(),
            runs: Vec::new(),
            runs_for: None,
            memory,
            memory_for: None,
            models: HashMap::new(),
            models_loading: None,
            models_accounts: None,
            linear: None,
            linear_loading: false,
            linear_connecting: false,
            linear_waiting: false,
            linear_use_key: false,
            linear_key,
            linear_task: None,
            error: None,
            notice: None,
            fixture: false,
            watch_task: None,
            request: None,
            runs_task: None,
            models_task: None,
            opening: None,
            message_placeholder: None,
            webhook: Default::default(),
            _memory_events: memory_events,
            _accounts: cx.observe_global::<crate::settings::accounts::AccountsSnapshotCache>(
                Self::follow_accounts,
            ),
        };
        page.watch(cx);
        page
    }

    /// Fixtures: a canned snapshot and history, no engine.
    pub fn fixture(
        state: Entity<AppState>,
        snapshot: AutomationsSnapshot,
        runs: Vec<AutomationRun>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::new(state, cx);
        page.fixture = true;
        page.watch_task = None;
        page.local = Some(snapshot.clone());
        page.snapshot = Some(snapshot);
        page.runs = runs;
        page
    }

    /// Fixtures: `inbox`, `empty`, `detail`, `history`, `new`, `template`;
    /// anything else stays on the overview.
    pub fn fixture_show(&mut self, what: &str, cx: &mut Context<Self>) {
        let first = self
            .snapshot
            .as_ref()
            .and_then(|s| s.automations.first())
            .map(|v| v.automation.clone());
        match what {
            "launch" | "launch-menu" => self.fixture_launch(what == "launch-menu", cx),
            "inbox" => self.tab = Tab::Inbox,
            "empty" => {
                if let Some(s) = self.snapshot.as_mut() {
                    s.automations.clear();
                    s.pending.clear();
                    s.inbox.clear();
                }
            }
            "detail" | "history" => {
                if let Some(a) = first {
                    let runs = std::mem::take(&mut self.runs);
                    self.open_automation(&a.id, cx);
                    self.runs = runs;
                    self.runs_for = Some(a.id.clone());
                    if what == "history" {
                        self.edit(|d| d.tab = editor::DetailTab::History, cx);
                    }
                }
            }
            "new" => self.open_new(None, cx),
            // A timer for a bug (H8): the message_chat form.
            "message" => {
                let bug = self.state.read(cx).sidebar_preferences.hive.first().map(|bug| {
                    bug.session_id.clone()
                });
                let chat = bug.and_then(|bug| {
                    self.state.read(cx).chats.iter().find(|chat| chat.id == bug).cloned()
                });
                if let Some(chat) = chat {
                    let harness = chat.config.as_ref().map_or(HarnessId::ClaudeCode, |c| c.harness);
                    let project = chat.space_id.clone().unwrap_or_default();
                    self.open_new_message(None, chat.id, project, harness, cx);
                }
            }
            // A new automation after another one, and one whose upstream
            // was deleted (IM34).
            "chain" => {
                self.open_new(None, cx);
                self.add_trigger("automation", cx);
                self.add_trigger("automation", cx);
                self.edit(|d| d.set_upstream(1, "aut_deleted"), cx);
            }
            // A new automation with a folder trigger row (IM32).
            "folder" => {
                self.open_new(None, cx);
                self.add_trigger("folder", cx);
            }
            // The device select, on the Cloud computer, still waking.
            "cloud" | "cloud-waking" | "cloud-new" => {
                let computer = self.state.read(cx).cloud_computer_rows().first().cloned();
                if let Some((id, _)) = computer {
                    let snapshot = self.snapshot.clone();
                    self.set_target(Some(id), cx);
                    self.target_task = None;
                    if what != "cloud-waking" {
                        self.snapshot = snapshot;
                    }
                    if what == "cloud-new" {
                        self.open_new(None, cx);
                    }
                }
            }
            "template" => self.open_new(Some("triage-sentry"), cx),
            "linear" | "linear-waiting" => {
                if let Some(s) = self.snapshot.as_mut() {
                    s.sign_in = vec![halterio_proto::automations::LINEAR_INTEGRATION.into()];
                }
                self.linear_waiting = what == "linear-waiting";
                self.open_new(Some("triage-linear"), cx);
            }
            "linear-key" => {
                self.linear_use_key = true;
                self.open_new(Some("triage-linear"), cx);
            }
            "linear-connected" => {
                if let Some(s) = self.snapshot.as_mut() {
                    s.integrations.insert(
                        halterio_proto::automations::LINEAR_INTEGRATION.into(),
                        "Ada Lovelace".into(),
                    );
                }
                self.linear = Some(LinearCatalog {
                    teams: vec![
                        ("ENG".into(), "Engineering".into()),
                        ("OPS".into(), "Operations".into()),
                    ],
                    projects: vec!["Web app".into(), "Mobile".into()],
                });
                self.open_new(Some("triage-linear"), cx);
                self.edit(|d| d.set_linear_team(Some("ENG".into())), cx);
            }
            "stopped" | "stopped-detail" | "stopped-history" => self.fixture_stopped(what, cx),
            what if what.starts_with("unheld") => self.fixture_unheld(what, cx),
            // H15: a webhook automation that messages a bug, signed, with
            // its calls; and the one-time key box after Rotate.
            "webhook" | "webhook-key" | "webhook-calls" | "webhook-new" | "webhook-rotate" => {
                self.fixture_webhook(what, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    /// The unread inbox count, for the sidebar row: this device's, plus a
    /// Cloud computer's while the page shows it.
    pub fn unread(&self) -> usize {
        let local = self.local.as_ref().map_or(0, |s| s.inbox.len());
        let shown = self
            .target
            .as_ref()
            .and(self.snapshot.as_ref())
            .map_or(0, |s| s.inbox.len());
        local + shown
    }

    /// Whether `chat_id` is an automation's run (the sidebar's glyph), on
    /// this device or on the Cloud computer the page shows.
    pub fn is_automation_chat(&self, chat_id: &str) -> bool {
        [self.local.as_ref(), self.snapshot.as_ref()]
            .into_iter()
            .flatten()
            .any(|s| s.chats.contains_key(chat_id))
    }

    /// Params for a call to the shown device.
    fn params(&self, params: serde_json::Value) -> serde_json::Value {
        device::with_target(params, self.target.as_deref())
    }

    fn engine(&self, cx: &Context<Self>) -> Option<crate::state::EngineHandle> {
        self.state.read(cx).engine().cloned()
    }

    /// Start streaming once the engine is attached (the shell calls this
    /// whenever it shows the page).
    pub fn ensure_watch(&mut self, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        if self.watch_task.is_none() {
            self.watch(cx);
        }
        // Which Cloud computers there are (the device select).
        self.state
            .update(cx, |state, cx| state.refresh_cloud_computers_if_stale(cx));
        // A Cloud computer that was deleted: back to this device.
        if let Some(target) = self.target.clone() {
            if !self
                .device_choices(cx)
                .iter()
                .any(|(id, _)| id.as_deref() == Some(&target))
            {
                self.set_target(None, cx);
            } else if self.target_task.is_none() {
                self.watch_target(cx);
            }
        }
    }

    /// Stream the engine's snapshot, reconnecting with backoff.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_AUTOMATIONS, serde_json::json!({}))
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            let Ok(snapshot) = serde_json::from_value::<AutomationsSnapshot>(value)
                            else {
                                continue;
                            };
                            if this
                                .update(cx, |page, cx| page.apply(None, snapshot, cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => {
                        let _ = this.update(cx, |page, cx| {
                            if page.target.is_none() {
                                page.unsupported = true;
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(_) => {}
                }
                cx.background_executor()
                    .timer(Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    /// Stream the shown Cloud computer's snapshot. Until it first answers,
    /// the calls may start it (`wakeCloudComputer`); meanwhile the page
    /// reads "Waking…". A refusal (its cloud provider won't start it) shows and is retried
    /// with backoff. Once it has answered, a dropped stream (the edge put
    /// the computer to sleep) reconnects WITHOUT waking it: an open page is
    /// viewing, and viewing never keeps a Cloud computer up (42cd8fa).
    fn watch_target(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(target)) = (self.engine(cx), self.target.clone()) else {
            return;
        };
        let mut params = self.params(serde_json::json!({}));
        self.target_task = Some(cx.spawn(async move |this, cx| {
            let mut retry = 1;
            loop {
                match engine
                    .client()
                    .subscribe_checked(methods::WATCH_AUTOMATIONS, params.clone())
                    .await
                {
                    Ok(mut stream) => {
                        while let Some(value) = stream.recv().await {
                            retry = 1;
                            device::stop_waking(&mut params);
                            let Ok(snapshot) = serde_json::from_value::<AutomationsSnapshot>(value)
                            else {
                                continue;
                            };
                            let applied = this.update(cx, |page, cx| {
                                page.apply(Some(target.clone()), snapshot, cx)
                            });
                            if applied.is_err() {
                                return;
                            }
                        }
                    }
                    Err(RpcError::UnknownMethod(_)) => {
                        let _ = this.update(cx, |page, cx| {
                            if page.target.as_deref() == Some(target.as_str()) {
                                page.unsupported = true;
                            }
                            cx.notify();
                        });
                        return;
                    }
                    Err(err) => {
                        let message = friendly("load the automations", &err.to_string());
                        let _ = this.update(cx, |page, cx| {
                            if page.target.as_deref() == Some(target.as_str()) {
                                page.target_error = Some(message);
                            }
                            cx.notify();
                        });
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(retry))
                    .await;
                retry = (retry * 2).min(15);
            }
        }));
    }

    /// A snapshot from `source` (`None`: this device).
    fn apply(
        &mut self,
        source: Option<String>,
        snapshot: AutomationsSnapshot,
        cx: &mut Context<Self>,
    ) {
        if source.is_none() {
            self.local = Some(snapshot.clone());
        }
        if source != self.target {
            cx.notify();
            return;
        }
        self.target_error = None;
        self.snapshot = Some(snapshot);
        self.open_waiting(cx);
        let open = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
        if let Some(id) = open {
            match self.view_of(&id).map(|v| v.automation.clone()) {
                None => self.back(cx),
                Some(current) => {
                    // An untouched page follows the engine (toggles, approvals).
                    let follow = self
                        .draft
                        .as_ref()
                        .is_some_and(|d| !d.saving && !d.dirty(cx) && d.base != current);
                    if follow {
                        let tab = self.draft.as_ref().map(|d| d.tab);
                        self.draft = Some(Draft::new(current, true, cx));
                        if let (Some(d), Some(tab)) = (self.draft.as_mut(), tab) {
                            d.tab = tab;
                        }
                    } else if let Some(d) = self.draft.as_mut()
                        && let Some(on) = stopped::enabled_to_follow(&d.base, &current)
                    {
                        // An edited page still follows a stop or a pause, so
                        // Save doesn't turn the automation back on (IM10).
                        d.set_enabled(on);
                    }
                    self.load_runs(&id, cx);
                }
            }
        }
        cx.notify();
    }

    // ---- requests -------------------------------------------------------

    fn call(
        &mut self,
        method: &'static str,
        params: serde_json::Value,
        done: impl FnOnce(&mut Self, serde_json::Value, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.error = None;
        let params = self.params(params);
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(value) => done(page, value, cx),
                    Err(err) => page.error = Some(friendly(automation_action(method), &err.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_runs(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.fixture {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let id = id.to_string();
        let params = self.params(serde_json::json!({ "id": id, "limit": 50 }));
        self.runs_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::LIST_AUTOMATION_RUNS, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                if let Ok(value) = result
                    && let Ok(runs) = serde_json::from_value(value["runs"].clone())
                {
                    page.runs = runs;
                    page.runs_for = Some(id);
                }
                cx.notify();
            });
        }));
    }

    fn load_memory(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.memory_for = Some(id.clone());
        if self.fixture {
            return;
        }
        self.memory
            .update(cx, |m, cx| m.set_text(String::new(), cx));
        self.call(
            methods::GET_AUTOMATION_MEMORY,
            serde_json::json!({ "id": id }),
            |page, value, cx| {
                let text = value["content"].as_str().unwrap_or_default().to_string();
                page.memory.update(cx, |m, cx| m.set_text(text, cx));
            },
            cx,
        );
    }

    /// The harness's models, for the model picker (once per harness).
    fn ensure_models(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if self.fixture
            || self.models.contains_key(&harness)
            || self.models_loading == Some(harness)
        {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.models_loading = Some(harness);
        self.models_accounts = self.accounts_in_use(cx);
        // Named: right after a switch the computer may still be on the last.
        let account = self
            .models_accounts
            .iter()
            .flatten()
            .find(|(agent, _)| *agent == harness)
            .map(|(_, id)| id);
        let params = self.params(serde_json::json!({ "harness": harness, "account": account }));
        self.models_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<Vec<Model>>(methods::LIST_MODELS, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.models_loading = None;
                page.models.insert(harness, result.unwrap_or_default());
                cx.notify();
            });
        }));
    }

    /// Who Linear is connected as, if it is.
    fn linear_user(&self) -> Option<&str> {
        self.snapshot
            .as_ref()?
            .integrations
            .get(halterio_proto::automations::LINEAR_INTEGRATION)
            .map(String::as_str)
    }

    /// Load Linear's teams and projects once it's connected.
    fn ensure_linear(&mut self, cx: &mut Context<Self>) {
        if self.fixture || self.linear.is_some() || self.linear_loading {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.linear_loading = true;
        let params = self.params(serde_json::json!({}));
        self.linear_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::LIST_LINEAR_TEAMS, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.linear_loading = false;
                page.linear = Some(match result {
                    Ok(value) => LinearCatalog::from_json(&value),
                    Err(_) => LinearCatalog::default(),
                });
                cx.notify();
            });
        }));
    }

    /// "Connect with Linear" redirects to a listener on the engine's own
    /// loopback, which a browser here can't reach on a Cloud computer: it
    /// takes an API key there.
    fn linear_sign_in_available(&self) -> bool {
        self.target.is_none()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.sign_in
                    .iter()
                    .any(|n| n == halterio_proto::automations::LINEAR_INTEGRATION)
            })
    }

    /// "Connect with Linear": open the consent page, then wait for the
    /// engine to see Linear's redirect.
    fn sign_in_linear(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.linear_waiting = true;
        self.error = None;
        let name = halterio_proto::automations::LINEAR_INTEGRATION;
        self.linear_task = Some(cx.spawn(async move |this, cx| {
            let started = engine
                .client()
                .call(
                    methods::START_AUTOMATION_INTEGRATION_LOGIN,
                    serde_json::json!({ "name": name }),
                )
                .await;
            let url = match started {
                Ok(value) => value["url"].as_str().unwrap_or_default().to_string(),
                Err(err) => {
                    let _ = this.update(cx, |page, cx| {
                        page.linear_waiting = false;
                        page.linear_use_key = true;
                        page.error = Some(friendly("start the sign-in", &err.to_string()));
                        cx.notify();
                    });
                    return;
                }
            };
            if this.update(cx, |_, cx| cx.open_url(&url)).is_err() {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1200))
                    .await;
                let status = engine
                    .client()
                    .call(
                        methods::POLL_AUTOMATION_INTEGRATION_LOGIN,
                        serde_json::json!({ "name": name }),
                    )
                    .await;
                let state = status
                    .as_ref()
                    .ok()
                    .and_then(|v| v["state"].as_str().map(str::to_string))
                    .unwrap_or_else(|| "failed".into());
                if state == "pending" {
                    continue;
                }
                let _ = this.update(cx, |page, cx| {
                    page.linear_waiting = false;
                    match (state.as_str(), status) {
                        ("done", Ok(value)) => {
                            page.linear = None;
                            let user = value["user"].as_str().unwrap_or("Linear").to_string();
                            page.notice = Some(format!("Linear is connected as {user}."));
                        }
                        (_, Ok(value)) if state == "failed" => {
                            page.error = Some(
                                value["message"]
                                    .as_str()
                                    .unwrap_or("Linear wasn’t connected.")
                                    .to_string(),
                            );
                        }
                        (_, Err(err)) => page.error = Some(friendly("finish the sign-in", &err.to_string())),
                        _ => {}
                    }
                    cx.notify();
                });
                return;
            }
        }));
        cx.notify();
    }

    fn cancel_linear_sign_in(&mut self, cx: &mut Context<Self>) {
        self.linear_waiting = false;
        self.linear_task = None;
        self.call(
            methods::POLL_AUTOMATION_INTEGRATION_LOGIN,
            serde_json::json!({ "name": halterio_proto::automations::LINEAR_INTEGRATION, "cancel": true }),
            |_, _, _| {},
            cx,
        );
    }

    fn disconnect_linear(&mut self, cx: &mut Context<Self>) {
        self.linear = None;
        self.call(
            methods::DISCONNECT_AUTOMATION_INTEGRATION,
            serde_json::json!({ "name": halterio_proto::automations::LINEAR_INTEGRATION }),
            |page, _, _| page.notice = Some("Linear is disconnected.".into()),
            cx,
        );
    }

    fn connect_linear(&mut self, cx: &mut Context<Self>) {
        let key = self.linear_key.read(cx).text().trim().to_string();
        if key.is_empty() {
            self.error = Some("Paste a Linear API key first.".into());
            cx.notify();
            return;
        }
        let Some(engine) = self.engine(cx) else {
            self.error = Some(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            cx.notify();
            return;
        };
        self.linear_connecting = true;
        self.error = None;
        let params = self.params(serde_json::json!({
            "name": halterio_proto::automations::LINEAR_INTEGRATION,
            "apiKey": key,
        }));
        self.linear_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CONNECT_AUTOMATION_INTEGRATION, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                page.linear_connecting = false;
                match result {
                    Ok(value) => {
                        page.linear_key
                            .update(cx, |i, cx| i.set_text(String::new(), cx));
                        page.linear = None;
                        let user = value["user"].as_str().unwrap_or("Linear").to_string();
                        page.notice = Some(format!("Linear is connected as {user}."));
                    }
                    Err(err) => page.error = Some(friendly("connect Linear", &err.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn view_of(&self, id: &str) -> Option<&AutomationView> {
        self.snapshot.as_ref()?.automation(id)
    }

    fn reset_menus(&mut self) {
        self.selects = Selects::default();
        self.webhook = Default::default();
    }

    fn open_automation(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(automation) = self.view_of(id).map(|v| v.automation.clone()) else {
            return;
        };
        self.reset_menus();
        self.draft = Some(Draft::new(automation, true, cx));
        self.view = View::Automation;
        self.error = None;
        self.notice = None;
        if self.runs_for.as_deref() != Some(id) {
            self.runs.clear();
        }
        self.load_runs(id, cx);
        self.scroll.reset();
        cx.notify();
    }

    /// A new automation, blank or from a template.
    fn open_new(&mut self, template_id: Option<&str>, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let projects = editor::device_projects(state, self.target.as_deref());
        let project = state
            .selected_space
            .clone()
            .filter(|id| projects.iter().any(|(p, _)| p == id))
            .or_else(|| projects.first().map(|(id, _)| id.clone()))
            .unwrap_or_default();
        let harness = HarnessId::ClaudeCode;
        let base = template_id
            .and_then(|id| template(id, &project, harness, &editor::local_tz()))
            .unwrap_or_else(|| Draft::blank(project, harness));
        self.reset_menus();
        self.draft = Some(Draft::new(base, false, cx));
        self.view = View::Automation;
        self.error = None;
        self.notice = None;
        self.scroll.reset();
        cx.notify();
    }

    fn duplicate_draft(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(mut copy)) = self.draft.as_ref().map(|d| d.to_automation(cx)) else {
            return;
        };
        copy.id = String::new();
        copy.name = format!("{} copy", copy.name);
        copy.enabled = false;
        // The choice is the original's (DAN-120).
        copy.action.allow_full_access = false;
        self.reset_menus();
        self.draft = Some(Draft::new(copy, false, cx));
        self.notice = Some("A copy, turned off. Save it to keep it.".into());
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.view = View::Overview;
        self.draft = None;
        self.reset_menus();
        self.error = None;
        self.scroll.reset();
        cx.notify();
    }

    fn set_enabled(&mut self, id: &str, enabled: bool, cx: &mut Context<Self>) {
        self.call(
            methods::SET_AUTOMATION_ENABLED,
            serde_json::json!({ "id": id, "enabled": enabled }),
            |_, _, _| {},
            cx,
        );
    }

    /// The page's Active switch: saved automations switch at once.
    fn toggle_active(&mut self, on: bool, cx: &mut Context<Self>) {
        let saved = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string);
        self.edit(|d| d.set_enabled(on), cx);
        if let Some(id) = saved {
            self.set_enabled(&id, on, cx);
        }
    }

    fn run_now(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.call(
            methods::RUN_AUTOMATION,
            serde_json::json!({ "id": id, "source": "Test" }),
            move |page, value, cx| {
                let runs: Vec<AutomationRun> =
                    serde_json::from_value(value["runs"].clone()).unwrap_or_default();
                page.notice = Some(match runs.first() {
                    Some(run) if run.status == RunStatus::Skipped => run.headline(),
                    Some(run) if run.status == RunStatus::Queued => {
                        "Queued: it starts when a slot frees up.".into()
                    }
                    Some(_) => {
                        "Started. Its session is in the sidebar, and Run history follows it.".into()
                    }
                    None => "Nothing started.".into(),
                });
                page.edit(|d| d.tab = editor::DetailTab::History, cx);
                page.load_runs(&id, cx);
            },
            cx,
        );
    }

    /// Save, then (for Test) run it.
    fn save_draft(&mut self, then_run: bool, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else {
            return;
        };
        if d.saving || self.fixture {
            return;
        }
        let draft = match d.to_automation(cx) {
            Ok(draft) => draft,
            Err(err) => {
                self.edit(|d| d.error = Some(err), cx);
                return;
            }
        };
        if message::asks_full_access(&draft) && !d.confirm_full_access() {
            self.edit(
                |d| {
                    d.error =
                        Some("Confirm Full access below, or choose a narrower permission.".into())
                },
                cx,
            );
            return;
        }
        // Only its button sets the choice in the form (`unheld`).
        let confirm = d.confirm_full_access() || draft.action.allow_full_access;
        let Some(engine) = self.engine(cx) else {
            let message = crate::user_error::engine_unavailable(self.state.read(cx));
            self.edit(|d| d.error = Some(message.into()), cx);
            return;
        };
        self.edit(
            |d| {
                d.saving = true;
                d.error = None;
            },
            cx,
        );
        // `knowsWebhooks`: this editor shows a webhook, so a save without
        // one takes it out (an older one's save keeps it).
        let params = self.params(serde_json::json!({
            "automation": draft,
            "confirmFullAccess": confirm,
            "knowsWebhooks": true,
        }));
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<Automation>(methods::SAVE_AUTOMATION, params)
                .await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(saved) => {
                        let id = saved.id.clone();
                        let tab = page.draft.as_ref().map(|d| d.tab);
                        let dropped = stopped::dropped_stop_condition(&draft, &saved);
                        let lost_webhook = editor::webhook::dropped(&draft, &saved);
                        page.draft = Some(Draft::new(saved, true, cx));
                        if let (Some(d), Some(tab)) = (page.draft.as_mut(), tab) {
                            d.tab = tab;
                        }
                        if let (Some(d), Some(text)) = (page.draft.as_mut(), dropped) {
                            d.restore_stop_when(text, cx);
                            d.error = Some(stopped::TOO_OLD.into());
                        }
                        if let (Some(d), true) = (page.draft.as_mut(), lost_webhook) {
                            d.error = Some(editor::webhook::TOO_OLD.into());
                        }
                        page.notice = None;
                        if then_run {
                            page.run_now(&id, cx);
                        }
                    }
                    Err(err) => page.edit(
                        |d| {
                            d.saving = false;
                            d.error = Some(friendly("save the automation", &err.to_string()));
                        },
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
    }

    fn test_draft(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_ref() else {
            return;
        };
        match d.id().map(str::to_string) {
            Some(id) if !d.dirty(cx) => self.run_now(&id, cx),
            _ => self.save_draft(true, cx),
        }
    }

    fn delete_draft(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.draft.as_ref().and_then(|d| d.id()).map(str::to_string) else {
            return;
        };
        self.call(
            methods::DELETE_AUTOMATION,
            serde_json::json!({ "id": id }),
            |page, _, cx| page.back(cx),
            cx,
        );
    }

    fn test_preflight(&mut self, automation: Automation, cx: &mut Context<Self>) {
        self.call(
            methods::TEST_AUTOMATION_PREFLIGHT,
            serde_json::json!({ "automation": automation }),
            |page, value, _| {
                let report: Option<PreflightReport> = serde_json::from_value(value).ok();
                page.notice = report.map(|r| match (r.error, r.run) {
                    (Some(error), _) => format!("The check failed: {error}"),
                    (None, true) => format!(
                        "It would run{}",
                        r.reason.map(|r| format!(": {r}")).unwrap_or_default()
                    ),
                    (None, false) => format!(
                        "It would skip: {}",
                        r.reason.unwrap_or_else(|| "no reason given".into())
                    ),
                });
            },
            cx,
        );
    }

    fn save_memory(&mut self, id: &str, clear: bool, cx: &mut Context<Self>) {
        let content = if clear {
            String::new()
        } else {
            self.memory.read(cx).text().to_string()
        };
        if clear {
            self.memory
                .update(cx, |m, cx| m.set_text(String::new(), cx));
        }
        self.call(
            methods::SET_AUTOMATION_MEMORY,
            serde_json::json!({ "id": id, "content": content }),
            |page, _, _| page.notice = Some("Notes saved.".into()),
            cx,
        );
    }

    fn resolve(&mut self, change: &str, approve: bool, cx: &mut Context<Self>) {
        let waits = self
            .snapshot
            .as_ref()
            .and_then(|s| s.pending.iter().find(|p| p.id == change))
            .and_then(|p| p.unheld.as_ref())
            .is_some_and(halterio_proto::automations::UnheldLevel::needs_choice);
        self.call(
            methods::RESOLVE_AUTOMATION_CHANGE,
            serde_json::json!({ "changeId": change, "approve": approve }),
            move |page, value, _| {
                // Secrets the agent asked for that expired before approval.
                let missing: Vec<&str> = value["missingSecrets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .collect();
                page.notice = Some(if !approve {
                    "Rejected.".into()
                } else if waits {
                    "Approved. It waits until you choose “Run with Full access” on its page.".into()
                } else if missing.is_empty() {
                    "Approved: the change is live.".into()
                } else {
                    format!(
                        "Approved. The secret you gave the agent for {} expired; enter it on \
                         the automation’s page.",
                        missing.join(", ")
                    )
                    .into()
                });
            },
            cx,
        );
    }

    fn update_run(
        &mut self,
        run: &str,
        read: Option<bool>,
        archived: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        // Feels instant: drop it from the inbox before the engine confirms.
        if let Some(snapshot) = self.snapshot.as_mut() {
            snapshot.inbox.retain(|r| r.id != run);
        }
        self.call(
            methods::UPDATE_AUTOMATION_RUN,
            serde_json::json!({ "runId": run, "read": read, "archived": archived }),
            |_, _, _| {},
            cx,
        );
    }

    fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.snapshot.as_mut() {
            snapshot.inbox.clear();
        }
        self.call(
            methods::UPDATE_AUTOMATION_RUN,
            serde_json::json!({ "allRead": true }),
            |_, _, _| {},
            cx,
        );
    }

    fn open_chat(&mut self, run: &AutomationRun, cx: &mut Context<Self>) {
        if let Some(chat) = &run.chat_id {
            if run.in_inbox() {
                self.update_run(&run.id, Some(true), None, cx);
            }
            cx.emit(AutomationsPageEvent::OpenChat(chat.clone()));
        }
    }

    fn create_with_agent(&mut self, cx: &mut Context<Self>) {
        let project = self.state.read(cx).selected_space.clone();
        cx.emit(AutomationsPageEvent::CreateWithAgent {
            project,
            prompt: "Help me set up a Halterio automation for this project. Ask me what it should \
                     do, when it should run (a schedule, a git or pull request event, or only on \
                     demand), what it may change and which tools it needs (Slack, Linear, …), \
                     then propose it with the create_automation tool so I can review and approve \
                     it."
            .into(),
        });
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    /// One run in the inbox or a history.
    fn render_run_row(
        &mut self,
        theme: &Theme,
        run: &AutomationRun,
        automation: Option<&str>,
        first: bool,
        inbox: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut meta = Vec::new();
        if let Some(name) = automation {
            meta.push(div().child(name.to_string()).into_any_element());
        }
        meta.push(div().child(run.trigger.label.clone()).into_any_element());
        if run.trigger.catch_up {
            meta.push(div().child("catch-up").into_any_element());
        }
        if let Some(stat) = run.diff_stat.filter(|d| !d.is_empty()) {
            meta.push(
                div()
                    .font_family(theme.font_mono.clone())
                    .child(format!(
                        "{} files +{} −{}",
                        stat.files, stat.insertions, stat.deletions
                    ))
                    .into_any_element(),
            );
        }
        meta.push(div().child(ago(run.created_at)).into_any_element());
        // What a run changed about its automation (a stop) gets its own
        // line, so a long summary can't clamp it away.
        let (detail, notes) = stopped::run_detail(run);
        let open_run = run.clone();
        let read_id = run.id.clone();
        let archive_id = run.id.clone();
        widgets::card_row(theme, first)
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(status_dot(theme, run))
                            .child(widgets::row_title(theme, run.headline())),
                    )
                    .child(widgets::meta_line(theme, meta))
                    .when_some(detail, |el, text| {
                        el.child(
                            div()
                                .mt(px(6.0))
                                .text_size(crate::typography::ui_rems(12.5))
                                .text_color(theme.text)
                                .line_clamp(3)
                                .child(SharedString::from(text)),
                        )
                    })
                    .when_some(notes, |el, text| {
                        el.child(
                            div()
                                .mt(px(4.0))
                                .text_size(crate::typography::ui_rems(12.5))
                                .text_color(theme.text_muted)
                                .line_clamp(2)
                                .child(SharedString::from(text)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap(px(4.0))
                    .when(run.chat_id.is_some(), |el| {
                        el.child(
                            widgets::text_action(theme, widgets::ActionTone::Filled, "Open session")
                                .id(SharedString::from(format!("run-open-{}", run.id)))
                                .on_click(
                                    cx.listener(move |page, _, _, cx| {
                                        page.open_chat(&open_run, cx)
                                    }),
                                ),
                        )
                    })
                    .when(inbox, |el| {
                        el.child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Mark read")
                                .id(SharedString::from(format!("run-read-{read_id}")))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.update_run(&read_id, Some(true), None, cx)
                                })),
                        )
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Settle")
                                .id(SharedString::from(format!("run-archive-{archive_id}")))
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.update_run(&archive_id, None, Some(true), cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl popover::ScrollRailHost for AutomationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for AutomationsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let mut column = if self.unsupported {
            column()
                .child(self.render_title(&theme, cx))
                .child(empty_card(
                    &theme,
                    "Not available",
                    if self.target.is_some() {
                        "This Cloud computer’s Halterio is too old for automations. Update it \
                         in Settings → Cloud to use them."
                    } else {
                        "This device’s Halterio is too old for automations. Update it to use them."
                    },
                ))
        } else if self.snapshot.is_none() {
            let (title, body) = match &self.target_error {
                Some(error) if self.target.is_some() => {
                    ("Can’t reach your Cloud computer", error.as_str())
                }
                _ if self.waking(cx) => (
                    "Waking your Cloud computer…",
                    "It was asleep. It starts in about a minute, then its automations show here.",
                ),
                _ => ("Loading…", ""),
            };
            column()
                .child(self.render_title(&theme, cx))
                .child(empty_card(&theme, title, body))
        } else {
            match self.view {
                View::Overview => self.render_overview(&theme, cx),
                View::Automation => self.render_editor(&theme, cx),
            }
        };
        if let Some(notice) = self.notice.clone() {
            column = column.child(
                div()
                    .mt(px(14.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.wash(0.05))
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(notice)),
            );
        }
        if let Some(error) = self.error.clone() {
            column = column.child(widgets::error_strip(&theme, error));
        }
        let scrollbar = popover::rail(self, "automations-page-scrollbar", &theme, cx);
        div()
            .id("automations-page")
            .debug_selector(|| "automations-page".into())
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("automations-page-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

// ---- pieces -------------------------------------------------------------------

/// Linear's teams (key, name) and project names.
#[derive(Clone, Default)]
struct LinearCatalog {
    teams: Vec<(String, String)>,
    projects: Vec<String>,
}

impl LinearCatalog {
    fn from_json(value: &serde_json::Value) -> Self {
        Self {
            teams: value["teams"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| {
                    Some((
                        t["key"].as_str()?.to_string(),
                        t["name"].as_str()?.to_string(),
                    ))
                })
                .collect(),
            projects: value["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect(),
        }
    }
}

/// The page column, wider than settings pages: tables and the gallery.
fn column() -> gpui::Div {
    widgets::page_column().max_w(px(980.0))
}

fn empty_card(theme: &Theme, title: &str, body: &str) -> AnyElement {
    widgets::section_card(theme)
        .mt(px(16.0))
        .child(
            widgets::card_row(theme, true).child(
                div()
                    .flex_1()
                    .child(widgets::row_title(theme, title.to_string()))
                    .when(!body.is_empty(), |el| {
                        el.child(widgets::meta_line(
                            theme,
                            vec![div().child(body.to_string()).into_any_element()],
                        ))
                    }),
            ),
        )
        .into_any_element()
}

fn outcome_color(theme: &Theme, run: &AutomationRun) -> gpui::Hsla {
    match (run.status, run.outcome) {
        (RunStatus::Failed | RunStatus::TimedOut, _) | (_, Some(Outcome::Failed)) => theme.danger,
        (RunStatus::AwaitingInput, _) | (_, Some(Outcome::Blocked)) => theme.warning,
        (_, Some(Outcome::Done)) => theme.success,
        _ => theme.text_muted,
    }
}

fn status_dot(theme: &Theme, run: &AutomationRun) -> AnyElement {
    let color = match run.status {
        RunStatus::Running | RunStatus::Queued => theme.accent,
        RunStatus::Skipped | RunStatus::Cancelled => theme.text_faint,
        _ => outcome_color(theme, run),
    };
    div()
        .flex_none()
        .size(px(7.0))
        .rounded_full()
        .bg(color)
        .into_any_element()
}

pub(crate) fn when(at: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    let today = Local::now().date_naive();
    if local.date_naive() == today {
        format!("today {}", local.format("%H:%M"))
    } else if local.date_naive() == today.succ_opt().unwrap_or(today) {
        format!("tomorrow {}", local.format("%H:%M"))
    } else {
        local.format("%a %b %-d, %H:%M").to_string()
    }
}

fn ago(at: DateTime<Utc>) -> String {
    let secs = (Utc::now() - at).num_seconds().max(0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

fn clip(text: &str, max: usize) -> String {
    let flat = text.replace('\n', " ");
    if flat.chars().count() <= max {
        flat
    } else {
        format!("{}…", flat.chars().take(max).collect::<String>())
    }
}

/// Engine errors arrive as `failed: …`; show the sentence.
fn friendly(action: &str, error: &str) -> String {
    let error = error
        .strip_prefix("failed: ")
        .or_else(|| error.strip_prefix("Failed: "))
        .unwrap_or(error);
    crate::user_error::describe(action, error)
}

/// What a page call was doing, for its failure message.
fn automation_action(method: &str) -> &'static str {
    match method {
        methods::DELETE_AUTOMATION => "delete the automation",
        methods::DISCONNECT_AUTOMATION_INTEGRATION => "disconnect the service",
        methods::GET_AUTOMATION_MEMORY => "load the automation’s memory",
        methods::SET_AUTOMATION_MEMORY => "save the automation’s memory",
        methods::LIST_AUTOMATION_RUNS => "load the runs",
        methods::RESOLVE_AUTOMATION_CHANGE => "resolve the change",
        methods::RUN_AUTOMATION => "run the automation",
        methods::SET_AUTOMATION_ENABLED => "change the automation",
        methods::SET_AUTOMATION_WEBHOOK_KEY => "change the webhook’s key",
        methods::TEST_AUTOMATION_PREFLIGHT => "run the check",
        methods::UPDATE_AUTOMATION_RUN => "update the run",
        _ => "do that",
    }
}
