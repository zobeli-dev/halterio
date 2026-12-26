//! The Cloud page (a sidebar nav item for people with Cloud): everything
//! that runs in the cloud, and how to stop it. One section per Cloud
//! computer, with its agents (sessions working, waiting on the person, or
//! with a sandbox) and, under a session, its sandbox; then this computer's
//! and the person's other computers' sessions that have sandboxes; then
//! sandboxes this app can't place, so nothing that is billed for is hidden.
//!
//! The account's sandboxes come from this engine (`CloudSandboxes`,
//! re-read every 3 s while one changes state, every 30 s otherwise, and not
//! while the page isn't drawn); Start, Stop and Delete are the account-wide
//! calls (`CloudSandboxStart` / `Stop` / `Delete`), which work while the
//! session's host sleeps. Computers are Settings → Cloud's, read the same
//! way and labelled with its words.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString,
    Subscription, Task, Window, div, prelude::*, px,
};
use halterio_proto::cloud_sandbox::{CloudSandboxList, SandboxView, SessionSandboxState};
use halterio_proto::{CloudComputer, view::Indicator};
use halterio_rpc::methods;

use super::model::{
    self, PageComputer, PageInput, PageModel, PageRow, PageSandbox, PageSession, SessionWork,
};
use crate::popover;
use crate::settings::widgets::{self, ActionTone};
use crate::state::AppState;
use crate::theme::Theme;

/// How often the page re-reads while something changes state, and otherwise.
const SETTLING_POLL: Duration = Duration::from_secs(3);
const QUIET_POLL: Duration = Duration::from_secs(30);

/// What the page asks of the window around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudOverviewEvent {
    OpenChat(String),
    /// Open the session, then its Sandbox surface.
    /// A session's Sandbox surface, on one of its sandboxes (its name;
    /// `None`: the first).
    OpenSandbox(String, Option<String>),
    /// Stop a working session (the composer's interrupt).
    Interrupt(String),
    /// Settings → Cloud: plan and Cloud computers.
    OpenSettings,
}

impl EventEmitter<CloudOverviewEvent> for CloudOverview {}

pub struct CloudOverview {
    state: Entity<AppState>,
    focus: FocusHandle,
    scroll: widgets::PageScroll,
    /// `None` until read; an engine or edge without sandboxes answers
    /// `available: false`, and the page shows only the computers.
    list: Option<CloudSandboxList>,
    /// Actions on their way, by key (`<id>:<what>`).
    busy: HashSet<String>,
    /// A sandbox whose Delete asks to be confirmed.
    confirm_delete: Option<String>,
    error: Option<SharedString>,
    last_drawn: Option<Instant>,
    poll_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    /// Fixtures: what time it is, and no engine to ask.
    fixture_now: Option<i64>,
    /// Model labels the model picker has seen (id → "Opus 5.5"): an agent
    /// row names its model the way the picker does.
    model_labels: std::collections::HashMap<String, String>,
    _observe: Subscription,
}

impl CloudOverview {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        // The picker's own label cache, read once: the page is made when
        // it opens, and labels only change when a catalog loads.
        let model_labels = state
            .read(cx)
            .data_dir
            .as_deref()
            .map(|dir| crate::settings::composer::ComposerDefaults::load(dir).model_labels)
            .unwrap_or_default();
        Self {
            state,
            focus: cx.focus_handle(),
            scroll: widgets::PageScroll::default(),
            list: None,
            busy: HashSet::new(),
            confirm_delete: None,
            error: None,
            last_drawn: None,
            poll_task: None,
            action_task: None,
            fixture_now: None,
            model_labels,
            _observe: observe,
        }
    }

    /// Fixtures: the edge's answer, and the time.
    pub fn fixture(&mut self, list: CloudSandboxList, now_ms: i64, cx: &mut Context<Self>) {
        self.list = Some(list);
        self.fixture_now = Some(now_ms);
        cx.notify();
    }

    /// Fixtures: the labels the model picker would have seen.
    pub fn fixture_model_labels(&mut self, labels: &[(&str, &str)], cx: &mut Context<Self>) {
        self.model_labels = labels
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string()))
            .collect();
        cx.notify();
    }

    /// Fixtures: show the end of the page.
    pub fn fixture_scroll_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Fixtures: Delete asks to be confirmed for `id`.
    pub fn fixture_confirm(&mut self, id: &str, cx: &mut Context<Self>) {
        self.confirm_delete = Some(id.to_string());
        cx.notify();
    }

    fn now_ms(&self) -> i64 {
        self.fixture_now
            .unwrap_or_else(|| Utc::now().timestamp_millis())
    }

    /// Start reading once the page is drawn; the loop ends by itself when
    /// it isn't drawn any more.
    fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        self.last_drawn = Some(Instant::now());
        if self.poll_task.is_some() || self.fixture_now.is_some() {
            return;
        }
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(engine)) =
                    this.update(cx, |page, cx| page.state.read(cx).engine().cloned())
                else {
                    break;
                };
                let list = engine
                    .client()
                    .call_as::<CloudSandboxList>(methods::CLOUD_SANDBOXES, serde_json::json!({}))
                    .await;
                let settling = this
                    .update(cx, |page, cx| {
                        match list {
                            Ok(list) => {
                                page.state.update(cx, |state, cx| {
                                    state.see_cloud_use(list.r#use.as_ref(), cx)
                                });
                                page.list = Some(list);
                            }
                            // An engine without the call: nothing to show.
                            Err(error) => {
                                tracing::debug!(%error, "CloudSandboxes failed");
                                page.list = page.list.take().filter(|list| list.available);
                            }
                        }
                        let computers_busy = page
                            .state
                            .read(cx)
                            .cloud_computer_list
                            .iter()
                            .any(CloudComputer::is_busy);
                        crate::settings::cloud::refresh_cloud_computers(&page.state, cx);
                        cx.notify();
                        computers_busy
                            || page
                                .list
                                .as_ref()
                                .is_some_and(|list| model::page_settling(&list.sandboxes))
                    })
                    .unwrap_or(false);
                let wait = if settling { SETTLING_POLL } else { QUIET_POLL };
                cx.background_executor().timer(wait).await;
                // Not drawn since the last read: the page is closed.
                let drawn = this
                    .update(cx, |page, _| {
                        page.last_drawn
                            .is_some_and(|at| at.elapsed() < wait + Duration::from_secs(2))
                    })
                    .unwrap_or(false);
                if !drawn {
                    break;
                }
            }
            this.update(cx, |page, _| page.poll_task = None).ok();
        }));
    }

    /// Read again now (after an action).
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.poll_task = None;
        self.ensure_polling(cx);
    }

    fn call(
        &mut self,
        key: String,
        method: &'static str,
        params: serde_json::Value,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.busy.insert(key.clone()) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.busy.remove(&key);
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.error = None;
        self.confirm_delete = None;
        cx.notify();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                page.busy.remove(&key);
                if let Err(error) = result {
                    page.error = Some(crate::user_error::rpc(what, &error).into());
                }
                page.reload(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn sandbox_action(&mut self, id: String, action: &'static str, cx: &mut Context<Self>) {
        let (method, what) = match action {
            "start" => (methods::CLOUD_SANDBOX_START, "start the sandbox"),
            "stop" => (methods::CLOUD_SANDBOX_STOP, "stop the sandbox"),
            _ => (methods::CLOUD_SANDBOX_DELETE, "delete the sandbox"),
        };
        self.call(
            format!("{id}:{action}"),
            method,
            serde_json::json!({ "id": id }),
            what,
            cx,
        );
    }

    fn computer_action(&mut self, id: String, start: bool, cx: &mut Context<Self>) {
        self.call(
            format!("{id}:{}", if start { "start" } else { "stop" }),
            if start {
                methods::CLOUD_COMPUTER_START
            } else {
                methods::CLOUD_COMPUTER_STOP
            },
            serde_json::json!({ "id": id }),
            if start {
                "start the Cloud computer"
            } else {
                "stop the Cloud computer"
            },
            cx,
        );
    }

    /// Whether the person has Cloud at all: the nav item shows then.
    pub fn offered(state: &AppState) -> bool {
        state.cloud_offered()
            && (state.cloud_ready()
                || !state.cloud_computer_list.is_empty()
                || !state.sidebar_preferences.cloud_sandboxes.is_empty())
    }

    /// The page's model from what the app knows and the edge's list.
    fn model(&self, cx: &gpui::App) -> PageModel {
        let state = self.state.read(cx);
        let now = Utc::now();
        let now_ms = self.now_ms();
        let cloud_computers: Vec<(String, Option<String>, String)> = state
            .cloud_computer_list
            .iter()
            .filter(|c| c.state != "deleting")
            .map(|c| (c.id.clone(), c.device_id.clone(), c.name.clone()))
            .collect();
        let cloud_devices: HashSet<&str> = cloud_computers
            .iter()
            .filter_map(|(_, device, _)| device.as_deref())
            .collect();
        let local = state.local_device_id.clone();
        let mut own: Vec<(String, String, bool)> = Vec::new();
        let mut sessions = Vec::new();
        for chat in state.chats.iter().filter(|chat| !chat.archived) {
            // A deleted sandbox costs nothing: the page leaves it out (the
            // session's own line and pane say it was deleted).
            let record = state
                .cloud_sandbox(&chat.id)
                .filter(|record| record.state != SessionSandboxState::Deleted)
                .cloned();
            let on_cloud = cloud_devices.contains(chat.device_id.as_str());
            if !on_cloud && record.is_none() {
                continue;
            }
            if !on_cloud && !own.iter().any(|(id, _, _)| *id == chat.device_id) {
                let this = local.as_deref() == Some(chat.device_id.as_str());
                let name = if this {
                    "This computer".to_string()
                } else {
                    state
                        .device_name(&chat.device_id)
                        .unwrap_or("Another computer")
                        .to_string()
                };
                own.push((chat.device_id.clone(), name, this));
            }
            let session = state.sessions.iter().find(|s| s.chat_id == chat.id);
            let work = match state.indicator_for(&chat.id, now) {
                Indicator::Working => SessionWork::Working {
                    since_ms: session
                        .and_then(|s| s.started_at)
                        .map(|at| at.timestamp_millis()),
                },
                Indicator::AwaitingInput => SessionWork::WaitingOnYou,
                _ => SessionWork::Done,
            };
            let active_at = session
                .filter(|_| matches!(work, SessionWork::Working { .. }))
                .map(|s| s.updated_at)
                .or(chat.last_message_at)
                .unwrap_or(chat.created_at)
                .timestamp_millis();
            let agent = chat.config.as_ref().map(|config| {
                let harness = crate::settings::SKILL_COMPLETION_HARNESSES
                    .iter()
                    .find(|(id, _)| *id == config.harness)
                    .map_or("Agent", |(_, name)| *name);
                match &config.model {
                    Some(model) => format!(
                        "{harness} \u{b7} {}",
                        model_label(config.harness, model, &self.model_labels)
                    ),
                    None => harness.to_string(),
                }
            });
            sessions.push(PageSession {
                chat_id: chat.id.clone(),
                device_id: chat.device_id.clone(),
                title: chat
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| "New session".into()),
                agent,
                work,
                active_at: active_at.min(now_ms),
                record,
            });
        }
        let edge: &[SandboxView] = self
            .list
            .as_ref()
            .filter(|list| list.available)
            .map_or(&[], |list| list.sandboxes.as_slice());
        model::group_page(PageInput {
            cloud_computers,
            own_computers: own,
            sessions,
            edge,
        })
    }
}

impl Focusable for CloudOverview {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl popover::ScrollRailHost for CloudOverview {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

// ── Rendering ───────────────────────────────────────────────────────────────

/// A model's name as the model picker shows it ("Opus 5.5"): the labels
/// its catalogs taught it, then Claude's curated list, then the id itself.
fn model_label(
    harness: halterio_proto::HarnessId,
    id: &str,
    labels: &std::collections::HashMap<String, String>,
) -> String {
    let base = id
        .strip_suffix("[1m]")
        .or_else(|| id.strip_suffix("-1m"))
        .unwrap_or(id);
    if let Some(label) = labels.get(id).or_else(|| labels.get(base)) {
        return label.clone();
    }
    if harness == halterio_proto::HarnessId::ClaudeCode
        && let Some(model) = halterio_harness::claude::catalog::static_models()
            .into_iter()
            .find(|model| model.id == base)
    {
        return model.label;
    }
    id.to_string()
}

fn action(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    tone: ActionTone,
    label: impl Into<SharedString>,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.accent;
    widgets::text_action(theme, tone, label)
        .id(id)
        .flex_none()
        .tab_index(0)
        .role(gpui::Role::Button)
        .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
        .when(!enabled, |el| el.opacity(0.5).cursor_default())
}

fn text(color: gpui::Hsla, copy: impl Into<SharedString>) -> AnyElement {
    div()
        .text_color(color)
        .child(copy.into())
        .into_any_element()
}

fn busy_text(theme: &Theme, key: SharedString, label: impl Into<SharedString>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(crate::loaders::ring_spinner(key, 11.0, theme.text_muted))
        .child(label.into())
        .into_any_element()
}

/// One line of a card: leading glyph, title over meta, actions at the end.
/// `indent` sets a sandbox under its session.
fn line(
    theme: &Theme,
    first: bool,
    indent: bool,
    glyph: AnyElement,
    title: AnyElement,
    meta: Vec<AnyElement>,
    actions: Vec<AnyElement>,
) -> gpui::Div {
    div()
        .mx(px(16.0))
        .py(px(10.0))
        .when(indent, |el| el.pl(px(30.0)).pt(px(0.0)))
        .when(!first && !indent, |el| {
            el.border_t_1().border_color(widgets::row_divider(theme))
        })
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x(px(12.0))
        .gap_y(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w(px(180.0))
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(16.0))
                        .mt(px(2.0))
                        .flex()
                        .justify_center()
                        .child(glyph),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title)
                        .when(!meta.is_empty(), |el| {
                            el.child(widgets::meta_line(theme, meta))
                        }),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .children(actions),
        )
}

fn glyph(theme: &Theme, path: &'static str, color: Option<gpui::Hsla>) -> AnyElement {
    crate::icons::icon(path)
        .size(px(15.0))
        .text_color(color.unwrap_or(theme.text_muted))
        .into_any_element()
}

impl CloudOverview {
    fn render_summary(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let mut meta: Vec<AnyElement> = Vec::new();
        let mut title = "Cloud".to_string();
        if let Some(providers) = state.cloud_providers() {
            use crate::cloud_providers as words;
            let names: Vec<String> = providers
                .connections
                .iter()
                .map(|c| words::provider_name(Some(providers), &c.provider))
                .collect();
            // Whose account it all runs in, and what is wrong with it.
            match names.as_slice() {
                [] => meta.push(text(theme.warning_muted, "No cloud provider connected")),
                [name] => title = format!("In your {name} account"),
                names => meta.push(text(theme.text_muted, names.join(", "))),
            }
            for connection in &providers.connections {
                let name = words::provider_name(Some(providers), &connection.provider);
                if let Some(problem) = words::connection_problem(connection, &name) {
                    meta.push(text(theme.warning_muted, problem.text));
                }
            }
        }
        if let Some(list) = self.list.as_ref().filter(|list| list.available) {
            // An edge without the setting has limits of its own.
            if state.cloud_use.is_none() {
                meta.push(text(
                    theme.text_muted,
                    model::running_summary(list.running, list.limit),
                ));
            }
        }
        if let Some(set) = &state.cloud_use {
            match (set.warning(), set.running) {
                // It starts with how many.
                (Some(warning), _) => meta.push(text(theme.warning_muted, warning.to_string())),
                (None, Some(running)) => meta.push(text(
                    theme.text_muted,
                    crate::cloud_use::running_text(running),
                )),
                (None, None) => {}
            }
            if let Some(most) = crate::cloud_use::maximum_text(set) {
                meta.push(text(theme.text_muted, most));
            }
        }
        let settings = action(
            theme,
            "cloud-overview-settings",
            ActionTone::Quiet,
            "Provider and computers",
            true,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(CloudOverviewEvent::OpenSettings)))
        .into_any_element();
        widgets::section_card(theme)
            .mt(px(20.0))
            .child(line(
                theme,
                true,
                false,
                glyph(theme, crate::icons::CLOUD, Some(theme.accent)),
                widgets::row_title(theme, title).into_any_element(),
                meta,
                vec![settings],
            ))
            .into_any_element()
    }

    fn render_computer_line(
        &mut self,
        computer: &CloudComputer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = computer.id.clone();
        let mut meta: Vec<AnyElement> = Vec::new();
        let starting = self.busy.contains(&format!("{id}:start"));
        let stopping = self.busy.contains(&format!("{id}:stop"));
        let label = crate::settings::cloud::computer_state_label_for(if starting {
            "starting"
        } else if stopping {
            "stopping"
        } else {
            &computer.state
        });
        if computer.is_busy() || starting || stopping {
            meta.push(busy_text(
                theme,
                SharedString::from(format!("cloud-overview-computer-{id}")),
                label,
            ));
        } else if computer.state == "error" {
            meta.push(text(
                theme.danger_muted,
                computer.error.clone().unwrap_or_else(|| label.to_string()),
            ));
        } else {
            meta.push(text(theme.text_muted, label));
        }
        if let Some(size) = self
            .list
            .as_ref()
            .and_then(|list| list.machines.iter().find(|m| m.id == computer.machine))
        {
            meta.push(text(theme.text_muted, size.label()));
        }
        if let Some(provider) = &computer.provider {
            meta.push(text(
                theme.text_muted,
                self.state.read(cx).cloud_provider_name(provider),
            ));
        }
        let mut actions = Vec::new();
        let idle = !computer.is_busy() && !starting && !stopping;
        if computer.is_ready() {
            let target = id.clone();
            actions.push(
                action(
                    theme,
                    SharedString::from(format!("cloud-overview-stop-{id}")),
                    ActionTone::Quiet,
                    "Stop",
                    idle,
                )
                .when(idle, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.computer_action(target.clone(), false, cx)
                    }))
                })
                .into_any_element(),
            );
        } else if matches!(computer.state.as_str(), "stopped" | "error") {
            let target = id.clone();
            actions.push(
                action(
                    theme,
                    SharedString::from(format!("cloud-overview-start-{id}")),
                    ActionTone::Filled,
                    "Start",
                    idle,
                )
                .when(idle, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.computer_action(target.clone(), true, cx)
                    }))
                })
                .into_any_element(),
            );
        }
        line(
            theme,
            true,
            false,
            glyph(
                theme,
                crate::icons::CLOUD,
                computer.is_ready().then_some(theme.accent),
            ),
            widgets::row_title(theme, computer.name.clone()).into_any_element(),
            meta,
            actions,
        )
        .into_any_element()
    }

    fn render_session(
        &mut self,
        row: &PageRow,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now_ms = self.now_ms();
        let session = &row.session;
        let mut meta: Vec<AnyElement> = Vec::new();
        let work = session.work.label(now_ms);
        meta.push(match session.work {
            SessionWork::Working { .. } => text(theme.accent, work),
            SessionWork::WaitingOnYou => text(theme.warning_muted, work),
            SessionWork::Done => text(theme.text_muted, work),
        });
        if let Some(agent) = &session.agent {
            meta.push(text(theme.text_muted, agent.clone()));
        }
        let chat = session.chat_id.clone();
        let mut actions = vec![
            action(
                theme,
                SharedString::from(format!("cloud-overview-open-{chat}")),
                ActionTone::Quiet,
                "Open",
                true,
            )
            .on_click(cx.listener({
                let chat = chat.clone();
                move |_, _, _, cx| cx.emit(CloudOverviewEvent::OpenChat(chat.clone()))
            }))
            .into_any_element(),
        ];
        if matches!(session.work, SessionWork::Working { .. }) {
            let chat = chat.clone();
            actions.push(
                action(
                    theme,
                    SharedString::from(format!("cloud-overview-interrupt-{chat}")),
                    ActionTone::Quiet,
                    "Stop agent",
                    true,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(CloudOverviewEvent::Interrupt(chat.clone()))
                }))
                .into_any_element(),
            );
        }
        let lead = match session.work {
            SessionWork::Working { .. } => crate::loaders::wing_spinner(
                format!("cloud-overview-wings-{chat}"),
                2.0,
                theme.glyph,
                cx.entity_id(),
                cx,
            )
            .into_any_element(),
            _ => glyph(theme, crate::icons::CHAT_ROUND_LINE, None),
        };
        let mut out = vec![
            line(
                theme,
                first,
                false,
                lead,
                widgets::row_title(theme, session.title.clone())
                    .truncate()
                    .into_any_element(),
                meta,
                actions,
            )
            .into_any_element(),
        ];
        for sandbox in row.sandbox.iter().chain(&row.more) {
            out.push(self.render_sandbox(Some(&chat), sandbox, None, true, theme, cx));
        }
        out
    }

    /// A sandbox: under its session (`indent`), or on its own with `title`.
    fn render_sandbox(
        &mut self,
        chat: Option<&str>,
        sandbox: &PageSandbox,
        title: Option<String>,
        indent: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = sandbox.state();
        let id = sandbox.edge_id().map(str::to_owned);
        let busy = |what: &str| {
            id.as_ref()
                .is_some_and(|id| self.busy.contains(&format!("{id}:{what}")))
        };
        // A named one says its name beside the word.
        let noun = model::sandbox_label(sandbox.name());
        let mut head = format!("{noun} \u{b7} {}", model::state_words(state));
        if busy("stop") {
            head = format!("{noun} \u{b7} Stopping\u{2026}");
        } else if busy("start") {
            head = format!("{noun} \u{b7} Starting\u{2026}");
        } else if busy("delete") {
            head = format!("{noun} \u{b7} Deleting\u{2026}");
        }
        let running = sandbox.running();
        let title_el = div()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .text_size(crate::typography::ui_rems(12.5))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if state == SessionSandboxState::Error {
                        theme.danger
                    } else {
                        theme.text
                    })
                    .child(SharedString::from(match &title {
                        Some(title) => format!("{title} \u{b7} {}", model::state_words(state)),
                        None => head,
                    })),
            )
            .into_any_element();
        let mut meta: Vec<AnyElement> = Vec::new();
        // What it runs, in its own words: the first thing to read.
        if let Some(command) = running.clone() {
            meta.push(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text.opacity(0.85))
                    .child(SharedString::from(model::middle_truncate(&command, 60)))
                    .into_any_element(),
            );
        }
        if let Some(error) = sandbox.error() {
            meta.push(text(theme.danger_muted, error));
        }
        if let Some(size) = sandbox.size() {
            meta.push(text(theme.text_muted, size));
        }
        if let Some(awake) = model::awake_total(sandbox.seconds()) {
            meta.push(text(theme.text_muted, awake));
        }
        if let Some(provider) = sandbox
            .edge
            .as_ref()
            .and_then(|view| view.provider.as_deref())
        {
            meta.push(text(
                theme.text_muted,
                self.state.read(cx).cloud_provider_name(provider),
            ));
        }
        let mut actions: Vec<AnyElement> = Vec::new();
        let any_busy = busy("stop") || busy("start") || busy("delete");
        if let Some(id) = id.clone() {
            let confirming = self.confirm_delete.as_deref() == Some(id.as_str());
            if confirming {
                meta.push(text(
                    theme.text,
                    "Delete this sandbox? Its build caches are lost. The session’s files aren’t affected.",
                ));
                actions.push(
                    action(
                        theme,
                        SharedString::from(format!("cloud-overview-cancel-{id}")),
                        ActionTone::Quiet,
                        "Cancel",
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_delete = None;
                        cx.notify();
                    }))
                    .into_any_element(),
                );
                let target = id.clone();
                actions.push(
                    action(
                        theme,
                        SharedString::from(format!("cloud-overview-delete-yes-{id}")),
                        ActionTone::Danger,
                        "Delete sandbox",
                        !any_busy,
                    )
                    .debug_selector(|| "cloud-overview-delete-confirm".into())
                    .when(!any_busy, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.sandbox_action(target.clone(), "delete", cx)
                        }))
                    })
                    .into_any_element(),
                );
            } else {
                let awake = matches!(
                    state,
                    SessionSandboxState::Running
                        | SessionSandboxState::Idle
                        | SessionSandboxState::Syncing
                        | SessionSandboxState::Creating
                        | SessionSandboxState::Starting
                );
                if awake {
                    let target = id.clone();
                    actions.push(
                        action(
                            theme,
                            SharedString::from(format!("cloud-overview-sb-stop-{id}")),
                            ActionTone::Quiet,
                            "Stop sandbox",
                            !any_busy,
                        )
                        .when(!any_busy, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.sandbox_action(target.clone(), "stop", cx)
                            }))
                        })
                        .into_any_element(),
                    );
                } else if matches!(
                    state,
                    SessionSandboxState::Stopped | SessionSandboxState::Error
                ) {
                    let target = id.clone();
                    actions.push(
                        action(
                            theme,
                            SharedString::from(format!("cloud-overview-sb-start-{id}")),
                            ActionTone::Quiet,
                            "Start",
                            !any_busy,
                        )
                        .when(!any_busy, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.sandbox_action(target.clone(), "start", cx)
                            }))
                        })
                        .into_any_element(),
                    );
                }
                let target = id.clone();
                actions.push(
                    action(
                        theme,
                        SharedString::from(format!("cloud-overview-sb-delete-{id}")),
                        ActionTone::QuietDanger,
                        "Delete\u{2026}",
                        !any_busy,
                    )
                    .when(!any_busy, |el| {
                        el.on_click(cx.listener(move |this, _, _, cx| {
                            this.confirm_delete = Some(target.clone());
                            cx.notify();
                        }))
                    })
                    .into_any_element(),
                );
            }
        }
        if let Some(chat) = chat.map(str::to_owned) {
            let name = sandbox.name().map(str::to_owned);
            actions.push(
                action(
                    theme,
                    SharedString::from(match &name {
                        None => format!("cloud-overview-sb-open-{chat}"),
                        Some(name) => format!("cloud-overview-sb-open-{chat}-{name}"),
                    }),
                    ActionTone::Quiet,
                    "Open",
                    true,
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(CloudOverviewEvent::OpenSandbox(chat.clone(), name.clone()))
                }))
                .into_any_element(),
            );
        }
        let lead =
            if model::is_transitional(state) && state != SessionSandboxState::Running || any_busy {
                crate::loaders::ring_spinner(
                    SharedString::from(format!(
                        "cloud-overview-sb-spin-{}",
                        id.clone().unwrap_or_default()
                    )),
                    12.0,
                    theme.text_muted,
                )
                .into_any_element()
            } else {
                glyph(
                    theme,
                    crate::icons::SANDBOX,
                    Some(match state {
                        SessionSandboxState::Running => theme.accent,
                        SessionSandboxState::Error => theme.danger,
                        _ => theme.text_muted,
                    }),
                )
            };
        line(theme, !indent, indent, lead, title_el, meta, actions).into_any_element()
    }
}

impl gpui::Render for CloudOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_polling(cx);
        let theme = Theme::of(cx).for_settings_surface();
        let model = self.model(cx);
        let computers: Vec<CloudComputer> = self
            .state
            .read(cx)
            .cloud_computer_list
            .iter()
            .filter(|c| c.state != "deleting")
            .cloned()
            .collect();
        let signed_in = self.state.read(cx).cloud_offered();
        let mut column = widgets::page_column()
            .child(widgets::page_header(&theme, "Cloud", None))
            .child(widgets::page_subtitle(
                &theme,
                "Your agents in the cloud and the sandboxes they use.",
            ));
        if !signed_in {
            column = column.child(
                widgets::page_subtitle(&theme, "Sign in to see what runs in the cloud.")
                    .mt(px(20.0)),
            );
        } else {
            column = column
                .when_some(self.error.clone(), |el, message| {
                    el.child(
                        widgets::error_strip(&theme, message)
                            .id("cloud-overview-error")
                            .mt(px(16.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.error = None;
                                cx.notify();
                            })),
                    )
                })
                .child(self.render_summary(&theme, cx));
            // Nothing to add where there is no provider to make one at.
            if computers.is_empty()
                && self.state.read(cx).cloud_gate(None)
                    != Some(crate::cloud_providers::CloudGate::Unavailable)
            {
                let add = action(
                    &theme,
                    "cloud-overview-add",
                    ActionTone::Solid,
                    "Add a Cloud computer",
                    true,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(CloudOverviewEvent::OpenSettings)))
                .into_any_element();
                column = column.child(widgets::section(
                    &theme,
                    "Cloud computers",
                    widgets::section_card(&theme).mt_0().child(line(
                        &theme,
                        true,
                        false,
                        glyph(&theme, crate::icons::CLOUD, None),
                        widgets::row_title(&theme, "No Cloud computer yet").into_any_element(),
                        vec![text(
                            theme.text_muted,
                            "Add one to run agents while your own computers are off.",
                        )],
                        vec![add],
                    )),
                ));
            }
            let mut first_cloud = true;
            for section in &model.sections {
                let mut card = widgets::section_card(&theme).mt_0();
                let mut rows_first = true;
                if let PageComputer::Cloud { id, .. } = &section.computer
                    && let Some(computer) = computers.iter().find(|c| &c.id == id)
                {
                    card = card.child(self.render_computer_line(computer, &theme, cx));
                    rows_first = false;
                }
                if section.rows.is_empty() {
                    card = card.child(
                        div()
                            .mx(px(16.0))
                            .py(px(10.0))
                            .when(!rows_first, |el| {
                                el.border_t_1().border_color(widgets::row_divider(&theme))
                            })
                            .pl(px(25.0))
                            .text_size(crate::typography::ui_rems(12.5))
                            .text_color(theme.text_faint)
                            .child("No agents running here."),
                    );
                } else {
                    for (ix, row) in section.rows.iter().enumerate() {
                        let first = rows_first && ix == 0;
                        card = card.children(self.render_session(row, first, &theme, cx));
                    }
                }
                // A Cloud computer's card starts with its own row, so only
                // the first is labelled; the others follow under it.
                column = match &section.computer {
                    PageComputer::Cloud { .. } if first_cloud => {
                        first_cloud = false;
                        column.child(widgets::section(&theme, "Cloud computers", card))
                    }
                    PageComputer::Cloud { .. } => column.child(card.mt(px(12.0))),
                    PageComputer::Own { this: true, .. } => {
                        column.child(widgets::section(&theme, "This computer", card))
                    }
                    PageComputer::Own { .. } => {
                        column.child(widgets::section(&theme, section.name.clone(), card))
                    }
                };
            }
            if !model.others.is_empty() {
                let mut card = widgets::section_card(&theme).mt_0();
                for (ix, view) in model.others.iter().enumerate() {
                    let sandbox = PageSandbox {
                        record: None,
                        edge: Some(view.clone()),
                    };
                    let row = self.render_sandbox(
                        None,
                        &sandbox,
                        Some(model::other_title(view)),
                        false,
                        &theme,
                        cx,
                    );
                    card = card.child(if ix == 0 {
                        row
                    } else {
                        div()
                            .border_t_1()
                            .border_color(widgets::row_divider(&theme))
                            .child(row)
                            .into_any_element()
                    });
                }
                column = column.child(widgets::section(&theme, "Other sandboxes", card));
            }
        }
        let scrollbar = popover::rail(self, "cloud-overview-scrollbar", &theme, cx);
        let _ = window;
        div()
            .id("cloud-overview-host")
            .key_context("CloudOverview")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.confirm_delete.is_some() {
                    this.confirm_delete = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("cloud-overview")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::HarnessId;

    #[test]
    fn an_agent_row_names_its_model_as_the_picker_does() {
        let mut labels = std::collections::HashMap::new();
        // Claude's curated list names it without the picker ever loading.
        assert_eq!(
            model_label(HarnessId::ClaudeCode, "claude-opus-5-5", &labels),
            "Opus 5.5"
        );
        assert_eq!(
            model_label(HarnessId::ClaudeCode, "claude-opus-5-5[1m]", &labels),
            "Opus 5.5"
        );
        // Another agent's model: the label its catalog taught the picker.
        assert_eq!(
            model_label(HarnessId::Codex, "gpt-5.3-codex", &labels),
            "gpt-5.3-codex"
        );
        labels.insert("gpt-5.3-codex".to_string(), "GPT-5.3-Codex".to_string());
        assert_eq!(
            model_label(HarnessId::Codex, "gpt-5.3-codex", &labels),
            "GPT-5.3-Codex"
        );
    }
}
