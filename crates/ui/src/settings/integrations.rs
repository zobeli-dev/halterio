//! Settings → Integrations (docs/design/halterio-bot.md §11.6): the Halterio
//! bot. Connect Linear and link GitHub, so a mention there becomes a session;
//! pick the computer tasks run on; set how this computer takes them; and see
//! the recent tasks.
//!
//! The account half (links, where tasks run, the task list) is the edge's
//! `/bot/*`, which this computer's engine calls with the account sign-in
//! (`BotAccountSettings`, `BotSetTarget`, `BotTasks`, `BotLinearInstall`,
//! `BotLinkGithub`, `BotUnlink`). "This computer" is the engine's own Tasks
//! settings (`GetBotTaskSettings` / `SetBotTaskSettings`). With the bot
//! switched off on Halterio's servers the page says "Not available yet".

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use halterio_proto::SandboxLevel;
use halterio_proto::bot_account::{
    BotAccountSettings, BotGithubLinked, BotInstallLink, BotLinearLink, BotTaskList, BotTaskRecord,
    BotTaskState, CLOUD_TARGET,
};
use halterio_proto::bot_tasks::{BotTaskSettings, BotTaskSettingsStatus};
use halterio_rpc::methods;
use serde_json::json;

use crate::automations::glyphs;
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::shell::SettingsSection;
use crate::state::AppState;
use crate::theme::Theme;

const SUBTITLE: &str = "Delegate a Linear issue to Halterio, or mention @halterio on GitHub, \
                        and a session picks it up on one of your computers. It answers in the \
                        thread and links the pull request.";

/// How often the page looks for the Linear link while its consent page is
/// open in the browser, and for how long.
const LINK_POLL_EVERY: Duration = Duration::from_secs(3);
const LINK_POLL_FOR: Duration = Duration::from_secs(10 * 60);

/// What the page asks the shell to do.
pub enum IntegrationsEvent {
    /// Open a task's session.
    OpenSession(String),
    /// Open another Settings page (Cloud, where GitHub sign-in lives).
    OpenSettings(SettingsSection),
}

/// A link the person can remove.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Linear,
    Github,
}

impl Source {
    fn slug(self) -> &'static str {
        match self {
            Source::Linear => "linear",
            Source::Github => "github",
        }
    }
}

/// Which control is waiting on the engine.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    ConnectLinear,
    LinkGithub,
    Disconnect(Source),
    Target,
    Local,
}

pub struct IntegrationsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    account: Loadable<BotAccountSettings>,
    tasks: Loadable<Vec<BotTaskRecord>>,
    local: Loadable<BotTaskSettingsStatus>,
    busy: Option<Busy>,
    error: Option<SharedString>,
    /// Link GitHub found no GitHub sign-in in Halterio.
    github_sign_in_first: bool,
    confirm_disconnect: Option<Source>,
    /// Linear's consent page is open: the link count before it, and when.
    linear_pending: Option<(usize, Instant)>,
    target_select: widgets::SelectState,
    preset_select: widgets::SelectState,
    /// Fixtures: no engine calls.
    offline: bool,
    load_task: Option<Task<()>>,
    local_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    poll_task: Option<Task<()>>,
    _observe: Subscription,
}

impl EventEmitter<IntegrationsEvent> for IntegrationsPage {}

impl IntegrationsPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // Load once an engine is there (the page can open before it is).
        let observe = cx.observe(&state, |page, _, cx| {
            if !page.offline
                && matches!(page.account, Loadable::Idle)
                && page.state.read(cx).engine().is_some()
            {
                page.load(cx);
            }
            cx.notify();
        });
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            account: Loadable::Idle,
            tasks: Loadable::Idle,
            local: Loadable::Idle,
            busy: None,
            error: None,
            github_sign_in_first: false,
            confirm_disconnect: None,
            linear_pending: None,
            target_select: widgets::SelectState::default(),
            preset_select: widgets::SelectState::default(),
            offline: false,
            load_task: None,
            local_task: None,
            action_task: None,
            poll_task: None,
            _observe: observe,
        };
        if page.state.read(cx).engine().is_some() {
            page.load(cx);
        }
        page
    }

    /// For fixtures: show these replies and make no engine calls.
    #[doc(hidden)]
    pub fn show_fixture(
        &mut self,
        account: BotAccountSettings,
        tasks: Vec<BotTaskRecord>,
        local: Option<BotTaskSettingsStatus>,
        cx: &mut Context<Self>,
    ) {
        self.offline = true;
        self.load_task = None;
        self.local_task = None;
        self.account = Loadable::Ready(account);
        self.tasks = Loadable::Ready(tasks);
        self.local = local.map_or(Loadable::Idle, Loadable::Ready);
        cx.notify();
    }

    fn signed_in(&self, cx: &gpui::App) -> bool {
        self.state.read(cx).auth_user().is_some()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if !matches!(self.account, Loadable::Ready(_)) {
            self.account = Loadable::Loading;
        }
        if !matches!(self.tasks, Loadable::Ready(_)) {
            self.tasks = Loadable::Loading;
        }
        if !matches!(self.local, Loadable::Ready(_)) {
            self.local = Loadable::Loading;
        }
        let reader = engine.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let client = reader.client();
            let (account, tasks) = futures::join!(
                client.call_as::<BotAccountSettings>(methods::BOT_ACCOUNT_SETTINGS, json!({})),
                client.call_as::<BotTaskList>(methods::BOT_TASKS, json!({})),
            );
            this.update(cx, |page, cx| {
                match account {
                    Ok(settings) => page.apply_account(settings),
                    Err(error) => {
                        let message = crate::user_error::rpc("load Integrations", &error);
                        if matches!(page.account, Loadable::Ready(_)) {
                            page.error = Some(message.into());
                        } else {
                            page.account = Loadable::Error(message);
                        }
                    }
                }
                match tasks {
                    Ok(list) => page.tasks = Loadable::Ready(list.tasks),
                    Err(error) => {
                        let message = crate::user_error::rpc("load your recent tasks", &error);
                        if !matches!(page.tasks, Loadable::Ready(_)) {
                            page.tasks = Loadable::Error(message);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        self.local_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<BotTaskSettingsStatus>(methods::GET_BOT_TASK_SETTINGS, json!({}))
                .await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(status) => page.local = Loadable::Ready(status),
                    Err(error) => {
                        page.local = Loadable::Error(crate::user_error::rpc(
                            "load this computer’s task settings",
                            &error,
                        ))
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Take a fresh account view; stop looking for the Linear link once it
    /// shows up.
    fn apply_account(&mut self, settings: BotAccountSettings) {
        if let Some((before, _)) = self.linear_pending
            && settings.linear.links.len() > before
        {
            self.linear_pending = None;
            self.poll_task = None;
        }
        if settings.github.linked.is_some() {
            self.github_sign_in_first = false;
        }
        self.account = Loadable::Ready(settings);
    }

    /// One account call; `apply` takes its reply.
    fn act<T: serde::de::DeserializeOwned + 'static>(
        &mut self,
        busy: Busy,
        method: &'static str,
        params: serde_json::Value,
        action: &'static str,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() || self.offline {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = Some(busy);
        cx.notify();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call_as::<T>(method, params).await;
            this.update(cx, |page, cx| {
                page.busy = None;
                match result {
                    Ok(value) => apply(page, value, cx),
                    Err(error) => page.error = Some(crate::user_error::rpc(action, &error).into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn connect_linear(&mut self, cx: &mut Context<Self>) {
        let before = self
            .account
            .ready()
            .map_or(0, |settings| settings.linear.links.len());
        self.act(
            Busy::ConnectLinear,
            methods::BOT_LINEAR_INSTALL,
            json!({}),
            "connect Linear",
            move |page, link: BotInstallLink, cx| {
                cx.open_url(&link.url);
                page.linear_pending = Some((before, Instant::now()));
                page.poll_for_link(cx);
            },
            cx,
        );
    }

    /// Re-read the account while Linear's page is open, until the link lands.
    fn poll_for_link(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LINK_POLL_EVERY).await;
                let reply = engine
                    .client()
                    .call_as::<BotAccountSettings>(methods::BOT_ACCOUNT_SETTINGS, json!({}))
                    .await;
                let keep = this
                    .update(cx, |page, cx| {
                        let Some((_, since)) = page.linear_pending else {
                            return false;
                        };
                        if let Ok(settings) = reply {
                            page.apply_account(settings);
                            cx.notify();
                        }
                        let still = page.linear_pending.is_some();
                        if still && since.elapsed() > LINK_POLL_FOR {
                            page.linear_pending = None;
                            return false;
                        }
                        still
                    })
                    .unwrap_or(false);
                if !keep {
                    return;
                }
            }
        }));
    }

    fn link_github(&mut self, cx: &mut Context<Self>) {
        self.act(
            Busy::LinkGithub,
            methods::BOT_LINK_GITHUB,
            json!({}),
            "link GitHub",
            |page, reply: BotGithubLinked, cx| {
                page.github_sign_in_first = reply.needs_github_sign_in;
                if let (Some(linked), Loadable::Ready(settings)) = (reply.linked, &mut page.account)
                {
                    settings.github.linked = Some(linked);
                }
                cx.notify();
            },
            cx,
        );
    }

    fn disconnect(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.confirm_disconnect != Some(source) {
            self.confirm_disconnect = Some(source);
            cx.notify();
            return;
        }
        self.confirm_disconnect = None;
        self.act(
            Busy::Disconnect(source),
            methods::BOT_UNLINK,
            json!({ "source": source.slug() }),
            match source {
                Source::Linear => "disconnect Linear",
                Source::Github => "unlink GitHub",
            },
            move |page, _: serde_json::Value, _| {
                if let Loadable::Ready(settings) = &mut page.account {
                    match source {
                        Source::Linear => settings.linear.links.clear(),
                        Source::Github => settings.github.linked = None,
                    }
                }
            },
            cx,
        );
    }

    fn set_target(&mut self, target: String, cx: &mut Context<Self>) {
        if self.account.ready().is_some_and(|s| s.target == target) {
            return;
        }
        self.act(
            Busy::Target,
            methods::BOT_SET_TARGET,
            json!({ "target": target }),
            "change where tasks run",
            |page, settings: BotAccountSettings, _| page.apply_account(settings),
            cx,
        );
    }

    fn save_local(&mut self, change: impl FnOnce(&mut BotTaskSettings), cx: &mut Context<Self>) {
        let Some(status) = self.local.ready() else {
            return;
        };
        let mut settings = status.settings.clone();
        change(&mut settings);
        if self.offline {
            if let Loadable::Ready(status) = &mut self.local {
                status.settings = settings;
            }
            cx.notify();
            return;
        }
        self.act(
            Busy::Local,
            methods::SET_BOT_TASK_SETTINGS,
            json!({ "settings": settings }),
            "save this computer’s task settings",
            |page, status: BotTaskSettingsStatus, _| page.local = Loadable::Ready(status),
            cx,
        );
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    // ---- rendering ----

    fn message_card(theme: &Theme, text: impl Into<SharedString>) -> AnyElement {
        widgets::section_card(theme)
            .child(
                div()
                    .p(px(16.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .line_height(crate::typography::ui_rems(18.0))
                    .text_color(theme.text_muted)
                    .child(text.into()),
            )
            .into_any_element()
    }

    fn row_text(theme: &Theme, title: &str, line: Option<String>) -> gpui::Div {
        let mut text = div()
            .flex_1()
            .min_w(px(180.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(widgets::row_title(theme, title.to_string()));
        if let Some(line) = line {
            text = text.child(
                div()
                    .text_size(crate::typography::ui_rems(12.0))
                    .line_height(crate::typography::ui_rems(17.0))
                    .text_color(theme.text_muted)
                    .child(line),
            );
        }
        text
    }

    fn button(
        &self,
        theme: &Theme,
        id: &'static str,
        tone: widgets::ActionTone,
        label: &'static str,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        widgets::action_button(theme, tone)
            .id(id)
            .flex_none()
            .child(label)
            .on_click(cx.listener(move |page, _, _, cx| on_click(page, cx)))
            .into_any_element()
    }

    fn render_links(
        &self,
        settings: &BotAccountSettings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.busy;
        // Linear.
        let (linear_path, linear_tint) = glyphs::tool("linear", theme);
        let linear_line = linear_status(&settings.linear.links, settings.linear.available);
        let linear_action = if settings.linear.links.is_empty() {
            settings.linear.available.then(|| {
                let waiting = self.linear_pending.is_some();
                self.button(
                    theme,
                    "integrations-linear-connect",
                    widgets::ActionTone::Filled,
                    match (busy == Some(Busy::ConnectLinear), waiting) {
                        (true, _) => "Opening…",
                        (false, true) => "Open again",
                        (false, false) => "Connect",
                    },
                    |page, cx| page.connect_linear(cx),
                    cx,
                )
            })
        } else {
            Some(self.disconnect_button(Source::Linear, theme, cx))
        };
        let linear = widgets::card_row(theme, true)
            .child(glyphs::tile(theme, linear_path, linear_tint, 28.0))
            .child(Self::row_text(
                theme,
                "Linear",
                Some(
                    if self.linear_pending.is_some() && settings.linear.links.is_empty() {
                        "Finish in your browser. This page updates when Linear is connected."
                            .to_string()
                    } else {
                        linear_line
                    },
                ),
            ))
            .children(linear_action);

        // GitHub.
        let github_line = github_status(settings, self.github_sign_in_first);
        let mut github_actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_none();
        if settings.github.linked.is_some() {
            if let Some(url) = settings.github.install_url.clone() {
                github_actions = github_actions.child(
                    widgets::action_button(theme, widgets::ActionTone::Quiet)
                        .id("integrations-github-install")
                        .child("Install app")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            github_actions =
                github_actions.child(self.disconnect_button(Source::Github, theme, cx));
        } else if self.github_sign_in_first {
            github_actions = github_actions.child(self.button(
                theme,
                "integrations-github-sign-in",
                widgets::ActionTone::Filled,
                "Sign in to GitHub",
                |_, cx| cx.emit(IntegrationsEvent::OpenSettings(SettingsSection::Cloud)),
                cx,
            ));
        } else {
            github_actions = github_actions.child(self.button(
                theme,
                "integrations-github-link",
                widgets::ActionTone::Filled,
                if busy == Some(Busy::LinkGithub) {
                    "Linking…"
                } else {
                    "Link"
                },
                |page, cx| page.link_github(cx),
                cx,
            ));
        }
        let github = widgets::card_row(theme, false)
            .child(glyphs::tile(theme, crate::icons::GITHUB_MARK, None, 28.0))
            .child(Self::row_text(theme, "GitHub", Some(github_line)))
            .child(github_actions);

        widgets::section(
            theme,
            "Accounts",
            widgets::section_card(theme)
                .mt_0()
                .child(linear)
                .child(github),
        )
        .into_any_element()
    }

    fn disconnect_button(
        &self,
        source: Source,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let confirming = self.confirm_disconnect == Some(source);
        let working = self.busy == Some(Busy::Disconnect(source));
        widgets::action_button(
            theme,
            if confirming {
                widgets::ActionTone::Danger
            } else {
                widgets::ActionTone::QuietDanger
            },
        )
        .id(SharedString::from(format!(
            "integrations-disconnect-{}",
            source.slug()
        )))
        .flex_none()
        .child(if working {
            "Disconnecting…"
        } else if confirming {
            "Disconnect for good"
        } else {
            "Disconnect"
        })
        .on_click(cx.listener(move |page, _, _, cx| page.disconnect(source, cx)))
        .into_any_element()
    }

    fn render_target(
        &self,
        settings: &BotAccountSettings,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let local = state.local_device_id.clone();
        let computers: Vec<(String, String)> = state
            .provider_devices()
            .map(|d| (d.id.clone(), d.name.clone()))
            .collect();
        let choices = target_choices(&settings.target, &computers, local.as_deref());
        let selected = choices
            .iter()
            .position(|c| c.id == settings.target)
            .unwrap_or_default();
        let ids: Vec<String> = choices.iter().map(|c| c.id.clone()).collect();
        let select = widgets::select(
            "integrations-target",
            "Tasks run on",
            theme,
            |page: &mut Self| &mut page.target_select,
        )
        .options(
            choices.iter().map(|c| {
                let option = widgets::SelectOption::new(c.label.clone());
                match c.detail {
                    Some(detail) => option.detail(detail),
                    None => option,
                }
            }),
            selected,
        )
        .width(220.0)
        .on_select(move |page, ix, _, cx| {
            if let Some(id) = ids.get(ix) {
                page.set_target(id.clone(), cx);
            }
        })
        .render(&self.target_select, cx);
        let line = if settings.target == CLOUD_TARGET {
            "Your Cloud computer starts when a task arrives, and stops again when it’s idle."
        } else {
            "If that computer is offline for an hour, the task goes to your Cloud computer."
        };
        widgets::section(
            theme,
            "Tasks run on",
            widgets::section_card(theme).mt_0().child(
                widgets::card_row(theme, true)
                    .child(Self::row_text(theme, "Computer", Some(line.to_string())))
                    .child(select),
            ),
        )
        .into_any_element()
    }

    fn render_local(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let card = match &self.local {
            Loadable::Idle | Loadable::Loading => Self::message_card(theme, "Loading…"),
            Loadable::Error(error) => Self::message_card(theme, error.clone()),
            Loadable::Ready(status) => {
                let settings = status.settings.clone();
                let enabled_text = Self::row_text(
                    theme,
                    "Take tasks from Linear and GitHub",
                    Some(
                        if status.cloud_computer {
                            "Tasks sent to this Cloud computer start sessions here."
                        } else {
                            "Tasks sent to this computer start sessions here, each in a \
                             worktree of its project."
                        }
                        .into(),
                    ),
                );
                let confirm_text = Self::row_text(
                    theme,
                    "Confirm before running",
                    Some(
                        "Each task waits for your approval first. The card shows on your \
                         phone too."
                            .into(),
                    ),
                );
                let review_text = Self::row_text(
                    theme,
                    "Have another agent review the changes",
                    Some(
                        "Codex reviews what Claude Code wrote, and the other way round. \
                         Its findings go back to the author before you hear it’s done."
                            .into(),
                    ),
                );
                let rows = [
                    ("integrations-local-enabled", enabled_text, settings.enabled),
                    (
                        "integrations-local-confirm",
                        confirm_text,
                        settings.confirm_first,
                    ),
                    (
                        "integrations-local-review",
                        review_text,
                        settings.cross_review,
                    ),
                ];
                let mut card = widgets::section_card(theme).mt_0();
                for (ix, (id, text, on)) in rows.into_iter().enumerate() {
                    card = card.child(
                        widgets::card_row(theme, ix == 0)
                            .id(id)
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.save_local(
                                    |s| match ix {
                                        0 => s.enabled = !on,
                                        1 => s.confirm_first = !on,
                                        _ => s.cross_review = !on,
                                    },
                                    cx,
                                )
                            }))
                            .child(text)
                            .child(widgets::toggle_switch(
                                theme,
                                on,
                                SharedString::from(format!("{id}-switch")),
                            )),
                    );
                }
                let presets = crate::automations::worktree_presets();
                let selected = presets
                    .iter()
                    .position(|(level, ..)| *level == settings.sandbox)
                    .unwrap_or(presets.len().saturating_sub(1));
                let levels: Vec<SandboxLevel> = presets.iter().map(|(level, ..)| *level).collect();
                let select = widgets::select(
                    "integrations-preset",
                    "Permissions",
                    theme,
                    |page: &mut Self| &mut page.preset_select,
                )
                .options(
                    presets.iter().map(|(_, label, detail)| {
                        widgets::SelectOption::new(*label).detail(*detail)
                    }),
                    selected,
                )
                .width(160.0)
                .menu_width(300.0)
                .on_select(move |page, ix, _, cx| {
                    if let Some(level) = levels.get(ix).copied() {
                        page.save_local(|s| s.sandbox = level, cx);
                    }
                })
                .render(&self.preset_select, cx);
                card = card.child(
                    widgets::card_row(theme, false)
                        .child(Self::row_text(
                            theme,
                            "Permissions",
                            Some(
                                "What a task’s session may do, in its own worktree. Never Full \
                                 access: a task brings text from Linear or GitHub."
                                    .into(),
                            ),
                        ))
                        .child(select),
                );
                card.into_any_element()
            }
        };
        widgets::section(theme, "This computer", card).into_any_element()
    }

    fn render_tasks(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let card = match &self.tasks {
            Loadable::Idle | Loadable::Loading => Self::message_card(theme, "Loading…"),
            Loadable::Error(error) => Self::message_card(theme, error.clone()),
            Loadable::Ready(tasks) if tasks.is_empty() => Self::message_card(
                theme,
                "None yet. Tasks from Linear and GitHub show up here.",
            ),
            Loadable::Ready(tasks) => {
                let now = Utc::now();
                let mut card = widgets::section_card(theme).mt_0();
                for (ix, task) in tasks.iter().enumerate() {
                    card = card.child(self.render_task(task, ix == 0, now, theme, cx));
                }
                card.into_any_element()
            }
        };
        widgets::section(theme, "Recent tasks", card).into_any_element()
    }

    fn render_task(
        &self,
        task: &BotTaskRecord,
        first: bool,
        now: DateTime<Utc>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        let computer = computer_label(&task.computer, |id| {
            state.device_name(id).map(str::to_string)
        });
        let open = task
            .chat_id
            .clone()
            .filter(|chat| session_reachable(state, chat, now));
        let (path, tint) = if task.source == "github" {
            (crate::icons::GITHUB_MARK, None)
        } else {
            glyphs::tool("linear", theme)
        };
        let (label, tone) = state_label(task.state);
        let tone = match tone {
            Tone::Good => theme.success,
            Tone::Bad => theme.danger,
            Tone::Needs => theme.warning,
            Tone::Quiet => theme.text_muted,
        };
        let mut meta = vec![
            div().text_color(tone).child(label).into_any_element(),
            div().child(SharedString::from(computer)).into_any_element(),
            div()
                .child(SharedString::from(crate::cloud::ago(task.updated_at, now)))
                .into_any_element(),
        ];
        if task.state == BotTaskState::Failed
            && let Some(outcome) = task.outcome.clone()
        {
            meta.push(div().child(SharedString::from(outcome)).into_any_element());
        }
        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_none();
        if let Some(url) = task.pull_request_url.clone() {
            actions = actions.child(
                widgets::action_button(theme, widgets::ActionTone::Quiet)
                    .id(SharedString::from(format!("integrations-pr-{}", task.id)))
                    .child("Pull request")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                    }),
            );
        }
        let title = if task.title.trim().is_empty() {
            "Untitled task".to_string()
        } else {
            task.title.clone()
        };
        let mut row = widgets::card_row(theme, first)
            .id(SharedString::from(format!("integrations-task-{}", task.id)))
            .child(glyphs::tile(theme, path, tint, 24.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(widgets::row_title(theme, title))
                    .child(widgets::meta_line(theme, meta)),
            )
            .child(actions);
        if let Some(chat) = open {
            let hover = theme.wash(0.04);
            row = row
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(IntegrationsEvent::OpenSession(chat.clone()))
                }));
        }
        row.into_any_element()
    }
}

// ---- what the page says (pure, tested below) ----

/// "Linked as Dana in Zobeli", the workspaces it isn't installed in, or how
/// to start.
fn linear_status(links: &[BotLinearLink], available: bool) -> String {
    let Some(first) = links.first() else {
        return if available {
            "Connect your Linear workspace, then delegate an issue to Halterio.".into()
        } else {
            "Linear can’t be connected on Halterio’s servers yet.".into()
        };
    };
    let mut line = match (
        first.user_name.as_deref(),
        first.organization_name.as_deref(),
    ) {
        (Some(name), Some(workspace)) => format!("Linked as {name} in {workspace}"),
        (Some(name), None) => format!("Linked as {name}"),
        (None, Some(workspace)) => format!("Linked in {workspace}"),
        (None, None) => "Linked".into(),
    };
    if links.len() > 1 {
        line.push_str(&format!(" and {} more", links.len() - 1));
    }
    if let Some(missing) = links.iter().find(|l| !l.installed) {
        let workspace = missing
            .organization_name
            .as_deref()
            .unwrap_or("that workspace");
        line.push_str(&format!(
            ". Halterio isn’t installed in {workspace} yet: a workspace admin connects it here"
        ));
    }
    line.push('.');
    line
}

fn github_status(settings: &BotAccountSettings, sign_in_first: bool) -> String {
    match &settings.github.linked {
        Some(link) => format!(
            "Linked as @{}. Mention @halterio in an issue or pull request.",
            link.login
        ),
        None if sign_in_first => "Sign in to GitHub in Halterio first, then link it here.".into(),
        None => "Link your GitHub sign-in so your mentions reach your computers.".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Good,
    Bad,
    Needs,
    Quiet,
}

fn state_label(state: BotTaskState) -> (&'static str, Tone) {
    match state {
        BotTaskState::Waiting => ("Waiting", Tone::Quiet),
        BotTaskState::Delivered => ("Starting", Tone::Quiet),
        BotTaskState::Running => ("Running", Tone::Quiet),
        BotTaskState::Asking => ("Needs you", Tone::Needs),
        BotTaskState::Finished => ("Done", Tone::Good),
        BotTaskState::Failed => ("Failed", Tone::Bad),
        BotTaskState::Other => ("Unknown", Tone::Quiet),
    }
}

/// The computer a task went to, as the page names it.
fn computer_label(computer: &str, name: impl Fn(&str) -> Option<String>) -> String {
    if computer == CLOUD_TARGET {
        return "Cloud computer".into();
    }
    name(computer).unwrap_or_else(|| "A computer no longer listed".into())
}

/// One choice in "Tasks run on".
#[derive(Debug, Clone, PartialEq)]
struct TargetChoice {
    id: String,
    label: String,
    detail: Option<&'static str>,
}

/// The Cloud computer first, then the account's computers (this one marked);
/// a saved target no longer listed stays, so the picker never lies.
fn target_choices(
    current: &str,
    computers: &[(String, String)],
    local: Option<&str>,
) -> Vec<TargetChoice> {
    let mut out = vec![TargetChoice {
        id: CLOUD_TARGET.into(),
        label: "Your Cloud computer".into(),
        detail: Some("Default"),
    }];
    for (id, name) in computers {
        out.push(TargetChoice {
            id: id.clone(),
            label: if name.trim().is_empty() {
                "Unnamed computer".into()
            } else {
                name.clone()
            },
            detail: (local == Some(id.as_str())).then_some("This computer"),
        });
    }
    if !out.iter().any(|c| c.id == current) {
        out.push(TargetChoice {
            id: current.to_string(),
            label: "A computer no longer listed".into(),
            detail: None,
        });
    }
    out
}

/// A task's session opens from the row when this workspace has it and its
/// computer is reachable.
fn session_reachable(state: &AppState, chat_id: &str, now: DateTime<Utc>) -> bool {
    state
        .visible_chats()
        .find(|chat| chat.id == chat_id)
        .is_some_and(|chat| state.device_online(&chat.device_id, now))
}

impl popover::ScrollRailHost for IntegrationsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for IntegrationsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let mut sections: Vec<AnyElement> = Vec::new();
        if !self.signed_in(cx) && !self.offline {
            sections.push(Self::message_card(
                &theme,
                "Sign in to Halterio to connect Linear and GitHub.",
            ));
        } else {
            match self.account.clone() {
                Loadable::Idle | Loadable::Loading => {
                    sections.push(Self::message_card(&theme, "Loading…"))
                }
                Loadable::Error(error) => sections.push(Self::message_card(&theme, error)),
                Loadable::Ready(settings) if !settings.intake => {
                    sections.push(Self::message_card(
                        &theme,
                        "Not available yet. Linear and GitHub tasks come to Halterio soon; \
                         this page fills in when they do.",
                    ));
                }
                Loadable::Ready(settings) => {
                    sections.push(self.render_links(&settings, &theme, cx));
                    sections.push(self.render_target(&settings, &theme, cx));
                    sections.push(self.render_local(&theme, cx));
                    sections.push(self.render_tasks(&theme, cx));
                }
            }
        }
        let scrollbar = widgets::rail(
            &mut self.scroll,
            "integrations-rail",
            &theme,
            cx,
            |page: &mut Self| &mut page.scroll,
        );
        div()
            .id("integrations-scroll-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("integrations-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Integrations", None))
                                .child(widgets::page_subtitle(&theme, SUBTITLE))
                                .children(sections),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halterio_proto::bot_account::BotGithubLink;

    fn link(name: Option<&str>, workspace: Option<&str>, installed: bool) -> BotLinearLink {
        BotLinearLink {
            organization_id: "org".into(),
            organization_name: workspace.map(str::to_string),
            user_id: "u".into(),
            user_name: name.map(str::to_string),
            installed,
            linked_at: 0,
        }
    }

    #[test]
    fn linear_says_who_and_where() {
        assert_eq!(
            linear_status(&[link(Some("Dana"), Some("Zobeli"), true)], true),
            "Linked as Dana in Zobeli."
        );
        assert_eq!(
            linear_status(&[link(None, Some("Zobeli"), true)], true),
            "Linked in Zobeli."
        );
        assert_eq!(
            linear_status(&[link(Some("Dana"), None, true)], true),
            "Linked as Dana."
        );
        assert_eq!(
            linear_status(
                &[
                    link(Some("Dana"), Some("Zobeli"), true),
                    link(Some("D"), Some("Side"), true)
                ],
                true
            ),
            "Linked as Dana in Zobeli and 1 more."
        );
    }

    #[test]
    fn linear_says_when_the_app_is_missing_or_unavailable() {
        let line = linear_status(&[link(Some("Dana"), Some("Zobeli"), false)], true);
        assert!(
            line.contains("Halterio isn’t installed in Zobeli yet"),
            "{line}"
        );
        assert!(linear_status(&[], true).starts_with("Connect your Linear workspace"));
        assert!(linear_status(&[], false).contains("can’t be connected"));
    }

    #[test]
    fn github_names_the_login_or_asks_for_a_sign_in() {
        let mut settings = BotAccountSettings::default();
        assert!(github_status(&settings, false).starts_with("Link your GitHub sign-in"));
        assert!(github_status(&settings, true).starts_with("Sign in to GitHub in Halterio"));
        settings.github.linked = Some(BotGithubLink {
            id: 1,
            login: "dana".into(),
            linked_at: 0,
        });
        assert!(github_status(&settings, false).starts_with("Linked as @dana."));
    }

    #[test]
    fn the_cloud_computer_comes_first_and_a_missing_target_stays() {
        let computers = vec![
            ("dev-1".to_string(), "Studio".to_string()),
            ("dev-2".to_string(), "  ".to_string()),
        ];
        let choices = target_choices("cloud", &computers, Some("dev-1"));
        assert_eq!(choices.len(), 3);
        assert_eq!(choices[0].id, "cloud");
        assert_eq!(choices[0].detail, Some("Default"));
        assert_eq!(choices[1].detail, Some("This computer"));
        assert_eq!(choices[2].label, "Unnamed computer");
        let choices = target_choices("dev-9", &computers, None);
        assert_eq!(choices.last().unwrap().id, "dev-9");
        assert_eq!(choices.last().unwrap().label, "A computer no longer listed");
    }

    #[test]
    fn task_states_and_computers_read_plainly() {
        assert_eq!(
            state_label(BotTaskState::Asking),
            ("Needs you", Tone::Needs)
        );
        assert_eq!(state_label(BotTaskState::Finished).0, "Done");
        assert_eq!(state_label(BotTaskState::Failed).1, Tone::Bad);
        assert_eq!(computer_label("cloud", |_| None), "Cloud computer");
        assert_eq!(computer_label("dev-1", |_| Some("Studio".into())), "Studio");
        assert_eq!(
            computer_label("dev-1", |_| None),
            "A computer no longer listed"
        );
    }
}
