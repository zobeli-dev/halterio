//! Settings → Providers: install and enable harnesses, one card row per agent.
//!
//! The state is PER-DEVICE and lives on the engine (`harness-prefs.json` in
//! its data dir): CLI installs are per-device, so enablement is too. The
//! page-header device switcher (the Accounts pattern) retargets both the
//! `ListHarnesses` probe and the `SetHarnessEnabled` writes at any registered
//! device over the relay-forwarded RPCs.
//!
//! Enablement follows DETECTION: every harness whose CLI probe passes is on
//! unless the user switched it off, so installing an agent is all it takes
//! for it to appear here and in the composer. A harness whose CLI is missing
//! on the target device renders dimmed with an install hint and is never
//! enabled (enabling an agent that can't run would only manufacture
//! NotInstalled errors at send time); an ENABLED agent can always be turned
//! OFF except the last one standing — the composer needs something to run.
//! Catalogs from engines predating the detection model can still stamp
//! enabled-but-uninstalled rows; the hint covers that too. The engine
//! enforces the same gates where the state lives, so a raced or stale toggle
//! self-corrects from the RPC reply.

use gpui::{
    AnyElement, Context, Entity, IntoElement, Render, SharedString, Task, Window, div, prelude::*,
    px,
};

use halterio_engine::registry::{HarnessDescriptor, descriptor_enabled};

use halterio_proto::{
    HarnessId, HarnessUpdateFailureKind, HarnessUpdatePhase, HarnessUpdatePolicy,
    HarnessUpdateStatus,
};

use halterio_rpc::methods;

use crate::motion;
use crate::pickers::visible_harnesses;
use crate::popover::{self, Loadable};
use crate::settings::accounts::{self, AccountsPage};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

#[path = "completion.rs"]
mod completion;

/// Left inset of an expanded provider's details: the header trigger's
/// padding, brand tile and gap, so the details start on the title's edge.
const DETAILS_INSET: f32 = 4.0 + 36.0 + 12.0;

/// Update policies in menu order: the short label, and the note shown under
/// the row title for the chosen one.
const UPDATE_POLICIES: [(HarnessUpdatePolicy, &str, &str); 3] = [
    (
        HarnessUpdatePolicy::Notify,
        "Notify",
        "Install only when you choose Update.",
    ),
    (
        HarnessUpdatePolicy::AutoWhenIdle,
        "Auto when idle",
        "Install automatically after active runs finish.",
    ),
    (
        HarnessUpdatePolicy::Off,
        "Off",
        "Don’t check for new versions.",
    ),
];

fn offers_install(harness: HarnessId, installed: bool, can_install: bool) -> bool {
    harness != HarnessId::Mock && !installed && can_install
}

fn install_hint(harness: HarnessId, enabled: bool, can_install: bool) -> String {
    if harness == HarnessId::Antigravity {
        return if can_install {
            "Install Antigravity to enable"
        } else {
            "Install Google’s Antigravity CLI (agy) to enable Antigravity"
        }
        .into();
    }
    let hint = if enabled {
        format!(
            "{} CLI not installed — turn it off or install it",
            cli_name(harness)
        )
    } else {
        format!("Install the {} CLI to enable", cli_name(harness))
    };
    if !can_install && let Some(command) = halterio_harness::install::manual_command(harness) {
        format!("{hint}. Install with `{command}`")
    } else {
        hint
    }
}

/// "1 account", "3 accounts".
fn account_count_label(count: usize) -> String {
    if count == 1 {
        "1 account".into()
    } else {
        format!("{count} accounts")
    }
}

fn install_label(name: &str) -> String {
    format!("Installing {name}…")
}

fn install_params(harness: HarnessId, target: &Option<String>) -> serde_json::Value {
    serde_json::json!({"harness": harness, "targetDeviceId": target})
}

/// The CLI named in the not-installed hint.
pub fn cli_name(harness: HarnessId) -> &'static str {
    match harness {
        HarnessId::ClaudeCode => "claude",
        HarnessId::Codex => "codex",
        HarnessId::Cursor => "cursor-agent",
        HarnessId::Devin => "devin",
        HarnessId::Grok => "grok",
        HarnessId::Hermes => "hermes",
        HarnessId::Pi => "pi",
        HarnessId::Opencode => "opencode",
        HarnessId::Antigravity => "Antigravity",
        HarnessId::Copilot => "copilot",
        HarnessId::OhMyPi => "omp",
        HarnessId::Mock => "mock",
    }
}

/// The failure was the update itself (its release is still known, so it can
/// be retried), not a failed check.
fn install_failed(status: &HarnessUpdateStatus) -> bool {
    status
        .error
        .as_ref()
        .is_some_and(|error| error.kind == HarnessUpdateFailureKind::Install)
}

/// A provider's version line: the installed version, plus only what the
/// Update button doesn't already say (progress, a failure), all in one muted
/// tone. Up-to-date providers, checks in flight and providers whose updates
/// aren't monitored show just the version, so rows don't flash through
/// states while checks run.
fn harness_update_label(status: &HarnessUpdateStatus, theme: &Theme) -> (SharedString, gpui::Hsla) {
    let installed = status
        .installed_version
        .as_deref()
        .map(|version| format!("v{version}"));
    let with = |detail: &str| match &installed {
        Some(version) => format!("{version} · {detail}"),
        None => detail.to_owned(),
    };
    let version_only = || installed.clone().unwrap_or_default();
    let label = match status.phase {
        HarnessUpdatePhase::Dormant
        | HarnessUpdatePhase::Checking
        | HarnessUpdatePhase::Current => version_only(),
        // The row's Update button already says it; one Halterio can only
        // describe (a command to run yourself) is just the version too.
        HarnessUpdatePhase::Available | HarnessUpdatePhase::ManualActionRequired
            if status.can_apply =>
        {
            version_only()
        }
        HarnessUpdatePhase::Available => match status.latest_version.as_deref() {
            Some(latest) => with(&format!("v{latest} available")),
            None => with("Update available"),
        },
        HarnessUpdatePhase::ManualActionRequired => version_only(),
        HarnessUpdatePhase::WaitingForIdle => with("Waiting for agent to be idle"),
        HarnessUpdatePhase::Preparing => with("Preparing update…"),
        HarnessUpdatePhase::Downloading => with("Downloading…"),
        HarnessUpdatePhase::Installing => with("Installing…"),
        HarnessUpdatePhase::Verifying => with("Verifying…"),
        HarnessUpdatePhase::Updated => with("Updated"),
        HarnessUpdatePhase::Failed if install_failed(status) => with("Update failed"),
        HarnessUpdatePhase::Failed => with("Couldn’t check for updates"),
    };
    let color = match status.phase {
        HarnessUpdatePhase::Failed => theme.danger_muted,
        _ => theme.text_faint,
    };
    (label.into(), color)
}

pub struct HarnessesPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    harnesses: Loadable<Vec<HarnessDescriptor>>,
    updates: Loadable<Vec<HarnessUpdateStatus>>,
    /// Which device's harnesses are shown/edited; `None` = this device (no
    /// passthrough). Retargeted by the page-header device switcher.
    target_device: Option<String>,
    device_select: widgets::SelectState,
    policy_selects: std::collections::HashMap<HarnessId, widgets::SelectState>,
    /// Last refused/failed toggle (engine guards), shown in the error strip.
    error: Option<String>,
    load_task: Option<Task<()>>,
    toggle_task: Option<Task<()>>,
    /// A toggle the engine hasn't answered yet: the switch shows it at once.
    pending_toggle: Option<(HarnessId, bool)>,
    /// Installs this page asked for, each with the call waiting on it.
    /// Several can run at once.
    install_tasks: std::collections::HashMap<HarnessId, Task<()>>,
    /// Re-lists the rows while the engine reports an install this page
    /// isn't waiting on (one started before the page was opened), so its
    /// end shows without a refresh.
    install_watch: Option<Task<()>>,

    expanded_harness: Option<HarnessId>,
    /// A transcript's "Log in": open this provider and start its sign-in
    /// once the rows land.
    pending_sign_in: Option<HarnessId>,
    /// That "Log in" was a Cloud chat's: open the API key field instead (the
    /// keys are what Cloud's helper machines run on).
    pending_key: bool,
    /// The expanded provider's Accounts section — one page, retargeted as
    /// providers expand, so every provider shares the same sign-in flow.
    accounts_page: Option<Entity<AccountsPage>>,
    /// Repaints the rows' account counts as the open Accounts section adds
    /// or forgets one.
    _observe_accounts: Option<gpui::Subscription>,
    update_task: Option<Task<()>>,
    update_action_task: Option<Task<()>>,
    /// "Check now" is running: the button says so, since rows no longer
    /// show "Checking…" while a check is in flight.
    checking_updates: bool,
    /// Just the rows, in a scroll of their own: first-run setup's agents
    /// step shows this device's providers exactly as Settings does.
    embedded: bool,
    /// The device switcher moved on and its rows are on the way: the old
    /// rows stay, dimmed and inert, so the block never blanks out.
    switching: bool,
    /// The connection the rows and the update stream came from. A
    /// replaced engine (an update restarts it) is asked again; the old
    /// connection only ever answers "connection closed".
    engine: Option<crate::state::EngineHandle>,
    _state_sub: Option<gpui::Subscription>,
}

impl HarnessesPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            harnesses: Loadable::Idle,
            updates: Loadable::Idle,
            target_device: None,
            device_select: widgets::SelectState::default(),
            policy_selects: Default::default(),
            error: None,
            load_task: None,
            toggle_task: None,
            pending_toggle: None,
            install_tasks: Default::default(),
            install_watch: None,

            expanded_harness: None,
            pending_sign_in: None,
            pending_key: false,
            accounts_page: None,
            _observe_accounts: None,
            update_task: None,
            update_action_task: None,
            checking_updates: false,
            embedded: false,
            switching: false,
            engine: None,
            _state_sub: None,
        };
        page._state_sub = Some(cx.observe(&page.state, |page: &mut Self, state, cx| {
            let replaced = match (state.read(cx).engine(), &page.engine) {
                (Some(engine), Some(seen)) => !engine.same_connection(seen),
                (Some(_), None) => true,
                (None, _) => false,
            };
            if replaced {
                page.reload(cx);
            }
        }));
        page.load(cx);
        let state = page.state.clone();
        crate::settings::cloud::refresh_cloud_computers(&state, cx);
        page
    }

    /// This device's rows alone, for a host that brings its own heading.
    pub fn new_embedded(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut page = Self::new(state, cx);
        page.embedded = true;
        page
    }

    pub(crate) fn harnesses(&self) -> &Loadable<Vec<HarnessDescriptor>> {
        &self.harnesses
    }

    /// The device the rows describe; `None` is this one.
    pub(crate) fn target_device(&self) -> Option<&str> {
        self.target_device.as_deref()
    }

    /// Re-probe the CLIs, keeping painted rows until the answer lands.
    pub(crate) fn reload(&mut self, cx: &mut Context<Self>) {
        let painted = matches!(self.harnesses, Loadable::Ready(_))
            .then(|| std::mem::replace(&mut self.harnesses, Loadable::Idle));
        let painted_updates = matches!(self.updates, Loadable::Ready(_))
            .then(|| std::mem::replace(&mut self.updates, Loadable::Idle));
        self.load(cx);
        if let Some(painted) = painted {
            self.harnesses = painted;
        }
        if let Some(painted) = painted_updates.filter(|_| matches!(self.updates, Loadable::Loading))
        {
            self.updates = painted;
        }
        cx.notify();
    }

    /// The refresh button: look for newly installed CLIs and check every
    /// agent for updates, the rows staying painted meanwhile.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
        self.check_updates(cx);
    }

    /// The page header's controls: refresh, then (when `devices`) the device
    /// switcher — Cloud among the devices manages the accounts every Cloud
    /// machine uses. First-run setup shows the same controls over its rows.
    pub(crate) fn render_toolbar(
        &mut self,
        theme: &Theme,
        devices: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy =
            self.checking_updates || self.switching || matches!(self.harnesses, Loadable::Loading);
        let refresh = div()
            .id("harnesses-refresh")
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label("Check for agents and updates")
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.05)))
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            .child(if busy {
                crate::loaders::ring_spinner("harnesses-refresh-spinner", 12.0, theme.text_muted)
                    .into_any_element()
            } else {
                crate::icons::icon(crate::icons::REFRESH)
                    .size(px(16.0))
                    .text_color(theme.text_muted)
                    .into_any_element()
            });
        let switcher = devices.then(|| self.render_device_switcher(theme, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(refresh)
            .children(switcher)
            .into_any_element()
    }

    fn toggle_agent_details(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        // Cloud's harnesses always open: that's where their accounts are added.
        let cloud = self.targets_cloud();
        if !self.harnesses.ready().is_some_and(|items| {
            items
                .iter()
                .any(|item| item.id == harness && (cloud || descriptor_enabled(item)))
        }) {
            return;
        }
        if self.expanded_harness == Some(harness) {
            self.expanded_harness = None;
        } else {
            self.expanded_harness = Some(harness);
            if accounts::signs_in(harness) {
                if let Some(accounts) = &self.accounts_page {
                    accounts.update(cx, |page, cx| page.set_embedded_harness(harness, cx));
                } else {
                    let state = self.state.clone();
                    let target = self.target_device.clone();
                    let page = cx.new(|cx| AccountsPage::new_embedded(state, target, harness, cx));
                    self._observe_accounts = Some(cx.observe(&page, |_, _, cx| cx.notify()));
                    self.accounts_page = Some(page);
                }
            }
        }
        cx.notify();
    }

    /// A failed run's "Log in": show `target`'s providers with `harness`
    /// open, and start its first sign-in option.
    pub(crate) fn sign_in(
        &mut self,
        target: Option<String>,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) {
        // A Cloud chat runs on a helper machine, which uses the Cloud API
        // keys: they're added on a Cloud computer's card, when there is one.
        let cloud = target.as_deref() == Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE);
        let target = match first_cloud_computer(self.state.read(cx)) {
            Some(computer) if cloud => Some(computer),
            _ => target,
        };
        self.pending_sign_in = Some(harness);
        self.pending_key = cloud;
        self.set_target_device(target, cx);
        self.run_pending_sign_in(cx);
    }

    fn run_pending_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(harness) = self.pending_sign_in else {
            return;
        };
        if self.switching || !matches!(self.harnesses, Loadable::Ready(_)) {
            return;
        }
        self.pending_sign_in = None;
        if self.expanded_harness != Some(harness) {
            self.toggle_agent_details(harness, cx);
        }
        if self.expanded_harness != Some(harness) {
            return;
        }
        let key = std::mem::take(&mut self.pending_key);
        if let Some(accounts) = &self.accounts_page {
            accounts.update(cx, |page, cx| {
                if key {
                    page.open_api_key(harness, cx);
                } else {
                    page.start_first_login(harness, cx);
                }
            });
        }
    }

    fn render_agent_details(
        &self,
        harness: HarnessId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accounts = accounts::signs_in(harness)
            .then(|| self.accounts_page.clone())
            .flatten()
            .map(|page| page.into_any_element());
        // No box of its own: the details continue the provider row on the
        // block's fill, indented to the row's title so they read as its
        // children, with switches and actions on the row's control edge.
        let content = div()
            .mx(px(16.0))
            .pl(px(DETAILS_INSET))
            .pb(px(16.0))
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(self.render_completion_for(harness, theme, cx))
            .children(self.render_updates_for(harness, theme, cx))
            .when_some(accounts, |details, accounts| details.child(accounts));
        if motion::reduced_motion(cx) {
            content.into_any_element()
        } else {
            motion::menu_in(format!("agent-details-{harness:?}"), content).into_any_element()
        }
    }

    /// The expanded provider's Updates section: the update policy, short
    /// labels in the menu and the chosen one explained under the title.
    fn render_updates_for(
        &self,
        harness: HarnessId,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Loadable::Ready(statuses) = &self.updates else {
            return None;
        };
        let status = statuses.iter().find(|status| status.harness == harness)?;
        let selected = UPDATE_POLICIES
            .iter()
            .position(|(policy, ..)| *policy == status.policy)
            .unwrap_or(0);
        let closed = widgets::SelectState::default();
        let policy_select = widgets::select(
            format!("harness-update-policy-{harness:?}"),
            "Update policy",
            theme,
            move |page: &mut Self| page.policy_selects.entry(harness).or_default(),
        )
        .options(
            UPDATE_POLICIES
                .iter()
                .map(|(_, label, _)| widgets::SelectOption::new(*label)),
            selected,
        )
        // Fits the longest label, so switching never resizes the trigger.
        .width(136.0)
        .on_select(move |page, selected, _, cx| {
            if let Some((policy, ..)) = UPDATE_POLICIES.get(selected) {
                page.set_update_policy(harness, *policy, cx);
            }
        })
        .render(self.policy_selects.get(&harness).unwrap_or(&closed), cx);
        let row = div()
            .min_h(px(52.0))
            .py(px(10.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(theme, "Update policy"))
                    .child(widgets::meta_line(
                        theme,
                        vec![div().child(UPDATE_POLICIES[selected].2).into_any_element()],
                    )),
            )
            .child(policy_select);
        Some(
            div()
                .flex()
                .flex_col()
                .child(widgets::details_label(theme, "Updates"))
                .child(row)
                .into_any_element(),
        )
    }

    /// Params with the `targetDeviceId` passthrough merged in.
    fn with_target(&self, mut value: serde_json::Value) -> serde_json::Value {
        if let (Some(target), Some(object)) = (&self.target_device, value.as_object_mut()) {
            object.insert("targetDeviceId".into(), serde_json::json!(target));
        }
        value
    }

    /// Escape that reached Settings unclaimed goes to the expanded provider's
    /// accounts (an open login) first. Returns whether it was consumed.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        self.expanded_harness.is_some()
            && self
                .accounts_page
                .as_ref()
                .is_some_and(|accounts| accounts.update(cx, |page, cx| page.dismiss_on_escape(cx)))
    }

    fn supports_updates(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let Some(engine) = state.engine() else {
            return false;
        };
        self.target_device.as_deref().map_or_else(
            || {
                engine
                    .engine_info()
                    .supports(halterio_proto::capabilities::HARNESS_UPDATES_V1)
            },
            |device| state.device_supports(device, halterio_proto::capabilities::HARNESS_UPDATES_V1),
        )
    }

    fn can_control_updates(&self, cx: &Context<Self>) -> bool {
        self.supports_updates(cx)
            && matches!(self.updates, Loadable::Ready(_))
            && self.target_device.as_ref().is_none_or(|device| {
                self.state
                    .read(cx)
                    .device_online(device, chrono::Utc::now())
            })
    }

    /// Retarget the page at another device: a different device is a different
    /// install/enablement world, so drop the rows and reload through it.

    pub(crate) fn set_target_device(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        widgets::close_select(self, |page: &mut Self| &mut page.device_select, cx);

        if self.target_device == target {
            cx.notify();
            return;
        }
        self.install_tasks.clear();
        self.install_watch = None;
        self.policy_selects.clear();
        self.target_device = target;
        if let Some(accounts) = &self.accounts_page {
            accounts.update(cx, |page, cx| {
                page.set_target_device(self.target_device.clone(), cx)
            });
        }
        self.error = None;
        let painted = matches!(self.harnesses, Loadable::Ready(_))
            .then(|| std::mem::replace(&mut self.harnesses, Loadable::Idle));
        self.updates = Loadable::Idle;
        self.update_task = None;
        self.update_action_task = None;
        self.load(cx);
        if let Some(painted) = painted.filter(|_| matches!(self.harnesses, Loadable::Loading)) {
            self.harnesses = painted;
            self.switching = true;
        }
        cx.notify();
    }

    /// `ListHarnesses` against the target device (installed probe + enabled
    /// set both come from where the CLIs actually live).
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.engine = Some(engine.clone());
        let params = self.with_target(serde_json::json!({}));
        let update_params = params.clone();
        let supports_updates = self.supports_updates(cx);

        self.harnesses = Loadable::Loading;
        self.updates = if supports_updates {
            Loadable::Loading
        } else {
            Loadable::Ready(Vec::new())
        };
        self.update_task = supports_updates.then(|| {
            let update_engine = engine.clone();
            cx.spawn(async move |this, cx| {
                let mut retry = 1;
                loop {
                    let subscribed = update_engine
                        .client()
                        .subscribe_checked(methods::WATCH_HARNESS_UPDATES, update_params.clone())
                        .await;
                    match subscribed {
                        Ok(mut stream) => {
                            while let Some(value) = stream.recv().await {
                                retry = 1;
                                let parsed =
                                    serde_json::from_value::<Vec<HarnessUpdateStatus>>(value)
                                        .map_err(|error| crate::user_error::describe("check for agent updates", &error));
                                if this
                                    .update(cx, |page, cx| {
                                        page.updates = match parsed {
                                            Ok(statuses) => Loadable::Ready(statuses),
                                            Err(error) => Loadable::Error(error),
                                        };
                                        cx.notify();
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        Err(error) => {
                            this.update(cx, |page, cx| {
                                page.updates = Loadable::Error(crate::user_error::describe("check for agent updates", &error));
                                cx.notify();
                            })
                            .ok();
                        }
                    }
                    if this
                        .update(cx, |page, cx| {
                            if !matches!(page.updates, Loadable::Error(_)) {
                                page.updates = Loadable::Error(
                                    "The connection dropped. Reconnecting…".into(),
                                );
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(retry))
                        .await;
                    retry = (retry * 2).min(15);
                }
            })
        });
        // Rows say which providers have no account (Cloud's say how many):
        // the same list the Accounts section shows, shared through its cache.
        let accounts_params = Some(self.with_target(serde_json::json!({ "forceUsage": false })));
        let accounts_key = self.target_device.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            if let Some(params) = accounts_params
                && let Ok(snapshot) = engine
                    .client()
                    .call(methods::LIST_AGENT_ACCOUNTS, params)
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|value| {
                        serde_json::from_value::<halterio_proto::AgentAccountsSnapshot>(value)
                            .map_err(|error| error.to_string())
                    })
            {
                this.update(cx, |_, cx| {
                    cx.default_global::<accounts::AccountsSnapshotCache>()
                        .0
                        .insert(accounts_key, snapshot);
                })
                .ok();
            }
            let result = engine.client().call(methods::LIST_HARNESSES, params).await;
            this.update(cx, |page, cx| {
                page.switching = false;
                let was_installing = page.engine_installs();
                page.harnesses = match result {
                    Ok(value) => match serde_json::from_value::<Vec<HarnessDescriptor>>(value) {
                        Ok(list) => Loadable::Ready(list),
                        Err(err) => Loadable::Error(crate::user_error::describe("load the agents", &err)),
                    },
                    Err(err) => Loadable::Error(crate::user_error::describe("load the agents", &err)),
                };
                // An install that ended while nobody waited on it: the
                // pickers learn of the new agent too.
                if was_installing
                    .iter()
                    .any(|harness| !page.engine_installs().contains(harness))
                {
                    crate::pickers::bump_harness_catalog(cx);
                }
                page.watch_installs(cx);
                page.run_pending_sign_in(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// For fixtures: show `descriptors` and `snapshot` as if the engine had
    /// answered, with `local` installs started from this page.
    #[doc(hidden)]
    pub fn fixture_rows(
        &mut self,
        descriptors: Vec<HarnessDescriptor>,
        snapshot: halterio_proto::AgentAccountsSnapshot,
        local: &[HarnessId],
        cx: &mut Context<Self>,
    ) {
        cx.default_global::<accounts::AccountsSnapshotCache>()
            .0
            .insert(self.target_device.clone(), snapshot);
        self.harnesses = Loadable::Ready(descriptors);
        self.updates = Loadable::Ready(Vec::new());
        for harness in local {
            self.install_tasks.insert(*harness, Task::ready(()));
        }
        cx.notify();
    }

    /// Installs the engine reports running on the target device.
    fn engine_installs(&self) -> Vec<HarnessId> {
        self.harnesses
            .ready()
            .map(|list| {
                list.iter()
                    .filter(|descriptor| descriptor.installing)
                    .map(|descriptor| descriptor.id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether `harness`'s CLI is being installed: by this page, or by the
    /// engine for an earlier visit.
    fn is_installing(&self, harness: HarnessId) -> bool {
        self.install_tasks.contains_key(&harness) || self.engine_installs().contains(&harness)
    }

    /// Keep re-listing while an install this page isn't waiting on runs.
    fn watch_installs(&mut self, cx: &mut Context<Self>) {
        let unwatched = self
            .engine_installs()
            .into_iter()
            .any(|harness| !self.install_tasks.contains_key(&harness));
        if !unwatched {
            self.install_watch = None;
            return;
        }
        if self.install_watch.is_some() {
            return;
        }
        self.install_watch = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            this.update(cx, |page, cx| {
                page.install_watch = None;
                page.reload(cx);
            })
            .ok();
        }));
    }

    /// Flip one harness on the target device. The reply carries the device's
    /// fresh catalog, so the rows repaint from the authoritative state in one
    /// round trip; refusals (engine guards) land in the error strip.
    fn toggle(&mut self, harness: HarnessId, enabled: bool, cx: &mut Context<Self>) {
        self.set_enabled(harness, enabled, cx);
    }

    fn cancel_install(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let target = self.target_device.clone();
        let params = install_params(harness, &target);
        cx.spawn(async move |this, cx| {
            if let Err(error) = engine.client().call(methods::CANCEL_INSTALL, params).await {
                this.update(cx, |page, cx| {
                    if page.target_device == target && page.is_installing(harness) {
                        page.error = Some(crate::user_error::rpc("cancel the install", &error));
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn install(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        if self.is_installing(harness) {
            return;
        }
        let params = install_params(harness, &self.target_device);
        let target = self.target_device.clone();
        self.error = None;
        let task = cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::INSTALL_HARNESS, params)
                .await
                .map_err(|error| error.to_string())
                .and_then(|value| {
                    serde_json::from_value::<Vec<HarnessDescriptor>>(value)
                        .map_err(|error| error.to_string())
                });
            this.update(cx, |page, cx| {
                if page.target_device != target {
                    return;
                }
                page.install_tasks.remove(&harness);
                match result {
                    Ok(list) => {
                        page.harnesses = Loadable::Ready(list);
                        crate::pickers::bump_harness_catalog(cx);
                        // A fresh agent usually needs a sign-in: the row
                        // offers it once the accounts are re-read.
                        page.reload(cx);
                    }
                    Err(error) => {
                        let name = page
                            .harnesses
                            .ready()
                            .and_then(|list| list.iter().find(|d| d.id == harness))
                            .map_or_else(|| "the agent".to_string(), |d| d.name.clone());
                        page.error = Some(crate::user_error::describe(
                            &format!("install {name}"),
                            &error,
                        ))
                    }
                }
                page.watch_installs(cx);
                cx.notify();
            })
            .ok();
        });
        self.install_tasks.insert(harness, task);
        cx.notify();
    }

    fn set_enabled(&mut self, harness: HarnessId, enabled: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.with_target(serde_json::json!({
            "harness": harness,
            "enabled": enabled,
        }));
        self.error = None;
        self.pending_toggle = Some((harness, enabled));
        cx.notify();
        self.toggle_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_HARNESS_ENABLED, params)
                .await;
            this.update(cx, |page, cx| {
                if page.pending_toggle == Some((harness, enabled)) {
                    page.pending_toggle = None;
                }
                match result {
                    Ok(value) => {
                        if let Ok(list) = serde_json::from_value::<Vec<HarnessDescriptor>>(value) {
                            page.harnesses = Loadable::Ready(list);
                        }
                        if !enabled && page.expanded_harness == Some(harness) {
                            page.expanded_harness = None;
                        }
                        // The composer caches its catalog per space — poke
                        // every Pickers to re-fetch, or the rail keeps the
                        // old set until restart.
                        crate::pickers::bump_harness_catalog(cx);
                    }
                    Err(err) => page.error = Some(crate::user_error::describe(if enabled { "turn on the agent" } else { "turn off the agent" }, &err)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if !self.can_control_updates(cx) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.with_target(serde_json::json!({}));
        self.error = None;
        self.checking_updates = true;
        cx.notify();
        self.update_action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CHECK_HARNESS_UPDATES, params)
                .await;
            this.update(cx, |page, cx| {
                page.checking_updates = false;
                match result {
                    Ok(value) => match serde_json::from_value::<Vec<HarnessUpdateStatus>>(value) {
                        Ok(statuses) => page.updates = Loadable::Ready(statuses),
                        Err(error) => page.error = Some(crate::user_error::describe("check for agent updates", &error)),
                    },
                    Err(error) => page.error = Some(crate::user_error::describe("check for agent updates", &error)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn apply_harness_update(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if !self.can_control_updates(cx) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.with_target(serde_json::json!({ "harness": harness }));
        self.error = None;
        self.update_action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::APPLY_HARNESS_UPDATE, params)
                .await;
            this.update(cx, |page, cx| {
                // Cancelling answers the apply call with "update cancelled".
                if let Err(error) = result
                    && !matches!(&error, halterio_rpc::RpcError::Failed(message) if message == "update cancelled")
                {
                    page.error = Some(crate::user_error::describe("update the agent", &error));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn cancel_harness_update(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        if !self.can_control_updates(cx) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.with_target(serde_json::json!({ "harness": harness }));
        self.update_action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::CANCEL_HARNESS_UPDATE, params)
                .await;
            this.update(cx, |page, cx| {
                if let Err(error) = result {
                    page.error = Some(crate::user_error::describe("cancel the update", &error));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_update_policy(
        &mut self,
        harness: HarnessId,
        policy: HarnessUpdatePolicy,
        cx: &mut Context<Self>,
    ) {
        if !self.can_control_updates(cx) {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = self.with_target(serde_json::json!({
            "harness": harness,
            "policy": policy,
        }));
        self.error = None;
        self.update_action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_HARNESS_UPDATE_POLICY, params)
                .await;
            this.update(cx, |page, cx| {
                if let Err(error) = result {
                    page.error = Some(crate::user_error::describe("change the update setting", &error));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Whether the page shows Cloud's providers: the accounts every Cloud
    /// machine uses, kept by the vault rather than installed on a device.
    fn targets_cloud(&self) -> bool {
        self.target_device.as_deref() == Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE)
    }

    /// The page-header device switcher (the Accounts pattern): platform glyph
    /// · name · presence dot · sort glyph, opening a dropdown of every
    /// registered device, then the Cloud computers under "Cloud". With Cloud
    /// on and no computer yet, one "Cloud" entry holds the API keys instead
    /// (once there is a computer, they're on its cards).
    fn render_device_switcher(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::icons::{self, icon};
        let (mut devices, local_id, cloud) = {
            let s = self.state.read(cx);
            (
                s.provider_devices().cloned().collect::<Vec<_>>(),
                s.local_device_id.clone(),
                s.cloud_enabled(),
            )
        };
        devices.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        // Cloud computers sit in their own group after the other devices.
        let (mut computers, mut devices): (Vec<_>, Vec<_>) = {
            let s = self.state.read(cx);
            devices.into_iter().partition(|d| s.is_cloud_computer(&d.id))
        };
        // A Cloud computer is a Direct Link host: it's in the device list
        // only while connected. Offer it anyway: its link redials on its own.
        let offline = offline_cloud_computers(self.state.read(cx), &computers);
        computers.extend(offline);
        let first_computer = devices.len();
        devices.extend(computers);
        let effective = self.target_device.clone().or_else(|| local_id.clone());
        let now = chrono::Utc::now();
        // Local device = no passthrough (calls stay direct).
        let mut targets: Vec<Option<String>> = Vec::new();
        let mut options = Vec::new();
        for (ix, device) in devices.iter().enumerate() {
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let computer = ix >= first_computer;
            let glyph = if computer {
                icons::CLOUD
            } else {
                crate::cloud::device_glyph(&device.id, &device.platform)
            };
            let muted = theme.text_muted;
            let option = widgets::SelectOption::new(device.name.clone()).leading(move || {
                icon(glyph)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element()
            });
            // A sleeping Cloud device says so; it wakes when asked.
            let presence = self.state.read(cx).device_presence(&device.id, now);
            let option = if is_local {
                option.detail("You")
            } else if matches!(
                presence,
                crate::cloud::Presence::Asleep | crate::cloud::Presence::Waking
            ) {
                option.detail(presence.label())
            } else {
                option
            };
            let option = if computer && ix == first_computer {
                option.group("Cloud")
            } else {
                option
            };
            options.push(option);
            targets.push((!is_local).then(|| device.id.clone()));
        }
        if (cloud && first_computer == devices.len()) || self.targets_cloud() {
            let muted = theme.text_muted;
            options.push(
                widgets::SelectOption::new(CLOUD_KEYS_LABEL).leading(move || {
                    icon(icons::CLOUD)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(muted)
                        .into_any_element()
                }),
            );
            targets.push(Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.to_string()));
        }
        let selected = match targets
            .iter()
            .position(|target| target.as_deref().or(local_id.as_deref()) == effective.as_deref())
        {
            Some(ix) => ix,
            // Not registered (yet): keep the current target reachable.
            None => {
                let muted = theme.text_muted;
                options.push(widgets::SelectOption::new("This device").leading(move || {
                    icon(icons::LAPTOP)
                        .size(px(16.0))
                        .flex_none()
                        .text_color(muted)
                        .into_any_element()
                }));
                targets.push(self.target_device.clone());
                options.len() - 1
            }
        };
        widgets::select(
            "harnesses-device-switcher",
            "Device",
            theme,
            |page: &mut Self| &mut page.device_select,
        )
        .options(options, selected)
        .menu_width(260.0)
        .heading("Devices")
        .on_select(move |page, ix, _, cx| {
            if let Some(target) = targets.get(ix) {
                page.set_target_device(target.clone(), cx);
            }
        })
        .render(&self.device_select, cx)
        .into_any_element()
    }

    fn rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = Theme::of(cx).for_settings_surface();
        let Loadable::Ready(list) = &self.harnesses else {
            return Vec::new();
        };
        let descriptors = visible_harnesses(list);
        // Cloud's providers are always on and installed on every machine:
        // only their accounts are managed here.
        let cloud = self.targets_cloud();
        let enabled_count = descriptors.iter().filter(|d| descriptor_enabled(d)).count();
        descriptors
            .into_iter()
            .enumerate()
            .map(|(ix, descriptor)| {
                let harness = descriptor.id;
                let installed = descriptor.installed;
                // On Cloud, "enabled" means it has an account; every row
                // still opens to add one.
                let has_account = descriptor_enabled(&descriptor);
                let enabled = cloud
                    || match self.pending_toggle {
                        Some((pending, on)) if pending == harness => on,
                        _ => has_account,
                    };
                // The one enabled harness left can't be switched off — the
                // composer needs something to run — but only when it could
                // actually run: an uninstalled last harness stays togglable
                // (its hint says to turn it off) and the composer handles the
                // resulting empty set (mirrors the engine guard).
                let last_enabled = enabled && enabled_count == 1 && installed;
                // Turning OFF never needs the CLI (a default-on agent the
                // user doesn't want must not be stuck on because it isn't
                // installed); turning ON still does.
                let interactive = !last_enabled && (enabled || installed);
                let (icon_path, tint) = crate::pickers::harness_brand_icon(harness);
                let installing = self.is_installing(harness);
                // An agent that runs here but has no account on this device:
                // the row says so and offers its sign-in, like a run that
                // failed signed out does. Only once the accounts are read.
                // "Signed out" when its only logins need a new sign-in.
                let sign_in_note = (!cloud
                    && installed
                    && enabled
                    && !installing
                    && halterio_proto::providers::signs_in(harness))
                .then(|| {
                    cx.try_global::<accounts::AccountsSnapshotCache>()
                        .and_then(|cache| cache.0.get(&self.target_device))
                })
                .flatten()
                .and_then(|snapshot| {
                    let accounts = accounts::provider_accounts(snapshot, harness);
                    if accounts.is_empty() {
                        Some("Not signed in")
                    } else if accounts.iter().all(|account| account.sign_in_needed) {
                        Some("Signed out")
                    } else {
                        None
                    }
                });
                let needs_sign_in = sign_in_note.is_some();

                let update = match &self.updates {
                    Loadable::Ready(statuses) => {
                        statuses.iter().find(|status| status.harness == harness)
                    }
                    _ => None,
                };

                // Not while an update swaps the CLI out: its Cancel sits there.
                let offer_sign_in = needs_sign_in
                    && update.is_none_or(|status| {
                        !matches!(
                            status.phase,
                            HarnessUpdatePhase::WaitingForIdle
                                | HarnessUpdatePhase::Preparing
                                | HarnessUpdatePhase::Downloading
                        )
                    });

                let mut meta: Vec<gpui::AnyElement> = Vec::new();
                // Installing REPLACES the not-installed hint in place, so the
                // row's text never shifts while the install runs.

                if installing {
                    meta.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(crate::loaders::ring_spinner(
                                format!("harness-install-spinner-{harness:?}"),
                                12.0,
                                theme.text_muted,
                            ))
                            .child(SharedString::from(install_label(&descriptor.name)))
                            .into_any_element(),
                    );
                } else if !installed {
                    meta.push(
                        div()
                            .text_color(theme.text_faint)
                            .child(SharedString::from(install_hint(
                                harness,
                                enabled,
                                descriptor.can_install,
                            )))
                            .into_any_element(),
                    );
                }
                // Not installed: the hint above says all there is.
                if let Some(status) = update.filter(|_| installed) {
                    let (text, color) = harness_update_label(status, &theme);
                    // Next to an Update button the version reads as the
                    // jump it would make: v1.2 → v1.3.
                    let next = status
                        .latest_version
                        .as_deref()
                        .filter(|_| {
                            status.can_apply
                                && matches!(
                                    status.phase,
                                    HarnessUpdatePhase::Available
                                        | HarnessUpdatePhase::ManualActionRequired
                                )
                        })
                        .filter(|latest| status.installed_version.as_deref() != Some(*latest));
                    if let Some(next) = next.filter(|_| !text.is_empty()) {
                        meta.push(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_color(color)
                                .child(text)
                                .child(
                                    crate::icons::icon(crate::icons::ARROW_RIGHT)
                                        .size(px(11.0))
                                        .text_color(color),
                                )
                                .child(format!("v{next}"))
                                .into_any_element(),
                        );
                    } else if !text.is_empty() {
                        meta.push(div().text_color(color).child(text).into_any_element());
                    }
                }
                if let Some(note) = sign_in_note {
                    meta.push(
                        div()
                            .text_color(theme.text_faint)
                            .child(note)
                            .into_any_element(),
                    );
                }
                if cloud {
                    let count = cx
                        .try_global::<accounts::AccountsSnapshotCache>()
                        .and_then(|cache| cache.0.get(&self.target_device))
                        .map(|snapshot| accounts::provider_accounts(snapshot, harness).len());
                    let label = match count {
                        Some(0) => Some((theme.text_faint, "No account".to_string())),
                        Some(count) => Some((theme.text_muted, account_count_label(count))),
                        None if !has_account => {
                            Some((theme.text_faint, "No account".to_string()))
                        }
                        None => None,
                    };
                    if let Some((color, label)) = label {
                        meta.push(div().text_color(color).child(label).into_any_element());
                    }
                }
                // widgets::row_tile with the brand tint honored (the Claude
                // mark keeps its orange, like the picker rail).
                let tile = div()
                    .flex_none()
                    .size(px(36.0))
                    .rounded(px(10.0))
                    .bg(theme.wash(0.06))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        crate::icons::icon(icon_path)
                            .size(px(16.0))
                            .text_color(tint.unwrap_or(theme.text_muted)),
                    );
                let expanded = enabled && self.expanded_harness == Some(harness);
                // The row's one update action sits inside the trigger, before
                // the chevron, so it appearing never moves the chevron; the
                // update policy lives in the expanded details.
                let update_action = update.and_then(|status| {
                    let (id, label, primary) = match status.phase {
                        HarnessUpdatePhase::Available
                        | HarnessUpdatePhase::ManualActionRequired
                            if status.can_apply =>
                        {
                            ("harness-update", "Update", true)
                        }
                        HarnessUpdatePhase::Failed
                            if status.can_apply && install_failed(status) =>
                        {
                            ("harness-update", "Retry update", true)
                        }
                        HarnessUpdatePhase::WaitingForIdle
                        | HarnessUpdatePhase::Preparing
                        | HarnessUpdatePhase::Downloading => {
                            ("harness-update-cancel", "Cancel", false)
                        }
                        _ => return None,
                    };
                    Some(
                        div()
                            .id((id, ix))
                            .flex_none()
                            .px(px(9.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .text_size(crate::typography::ui_rems(11.0))
                            .cursor_pointer()
                            .map(|button| {
                                if primary {
                                    button
                                        .bg(theme.accent_wash)
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.accent)
                                        .hover(|style| style.bg(theme.accent.opacity(0.16)))
                                } else {
                                    button
                                        .text_color(theme.text_muted)
                                        .hover(|style| style.bg(crate::theme::ink(0.05)))
                                }
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // Inside the details trigger: act, don't expand.
                                cx.stop_propagation();
                                if primary {
                                    this.apply_harness_update(harness, cx)
                                } else {
                                    this.cancel_harness_update(harness, cx)
                                }
                            }))
                            .child(label),
                    )
                });
                let header = widgets::card_row(&theme, ix == 0)
                    .id(("harness-row", ix))
                    .when(!installed && !installing, |el| {
                        el.opacity(0.55)
                    })
                    .child(
                        div()
                            .id(("harness-details-trigger", ix))
                            .group(format!("harness-details-{ix}"))
                            .flex_1()
                            .min_w(px(180.0))
                            .min_h(px(44.0))
                            .px(px(4.0))
                            .rounded(px(8.0))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .when(enabled, |el| {
                                el.role(gpui::Role::Button)
                                    .aria_label(format!("{} preferences", descriptor.name))
                                    .aria_expanded(expanded)
                                    .tab_index(0)
                                    .cursor_pointer()
                                    // No hover slab (it stopped short of the
                                    // toggle and boxed the row); the chevron
                                    // lifts instead, like a list disclosure.
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.toggle_agent_details(harness, cx)
                                    }))
                                    .on_key_down(cx.listener(
                                        move |page, event: &gpui::KeyDownEvent, _, cx| {
                                            if !event.is_held
                                                && matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                )
                                            {
                                                page.toggle_agent_details(harness, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            })
                            .child(tile)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(widgets::row_title(&theme, descriptor.name.clone()))
                                    .when(!meta.is_empty(), |label| {
                                        label.child(widgets::meta_line(&theme, meta))
                                    }),
                            )
                            .children(update_action)
                            .when(offer_sign_in, |el| {
                                el.child(
                                    div()
                                        .id(("harness-sign-in", ix))
                                        .debug_selector(move || format!("harness-sign-in-{harness:?}"))
                                        .flex_none()
                                        .px(px(9.0))
                                        .py(px(5.0))
                                        .rounded(px(6.0))
                                        .text_size(crate::typography::ui_rems(11.0))
                                        .cursor_pointer()
                                        .bg(theme.accent_wash)
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme.accent)
                                        .hover(|style| style.bg(theme.accent.opacity(0.16)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            // Inside the details trigger: this
                                            // opens them with the sign-in going.
                                            cx.stop_propagation();
                                            let target = this.target_device.clone();
                                            this.sign_in(target, harness, cx);
                                        }))
                                        .child("Sign in"),
                                )
                            })
                            // Install / Cancel sit with the row's other
                            // action, before the caret, so carets line up.
                            .when(
                                !cloud
                                    && offers_install(harness, installed, descriptor.can_install)
                                    && !installing,
                                |el| {
                                    el.child(
                                        widgets::ghost_action(&theme)
                                            .id(("harness-install", ix))
                                            .debug_selector(move || format!("harness-install-{harness:?}"))
                                            .flex_none()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.install(harness, cx)
                                            }))
                                            .child("Install"),
                                    )
                                },
                            )
                            .when(installing, |el| {
                                el.child(
                                    widgets::ghost_action(&theme)
                                        .id(("harness-cancel-install", ix))
                                        .debug_selector(move || format!("harness-cancel-install-{harness:?}"))
                                        .flex_none()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.cancel_install(harness, cx)
                                        }))
                                        .child("Cancel"),
                                )
                            })
                            // Always present so every row's controls hold
                            // their place; inert while the provider is off.
                            .child(
                                crate::icons::icon(if expanded {
                                    crate::icons::ALT_ARROW_DOWN
                                } else {
                                    crate::icons::ALT_ARROW_RIGHT
                                })
                                .size(px(14.0))
                                .flex_none()
                                .when(enabled, |caret| {
                                    caret
                                        .text_color(theme.text_muted)
                                        .group_hover(format!("harness-details-{ix}"), |s| {
                                            s.text_color(theme.text)
                                        })
                                })
                                .when(!enabled, |caret| {
                                    caret.text_color(theme.text_muted.opacity(0.35)) // contrast-exempt: disabled control
                                }),
                            ),
                    )
                    // Cloud's providers are always on: no switch.
                    .when(!cloud, |el| {
                        el.child(
                            widgets::toggle_switch(
                                &theme,
                                enabled,
                                format!("harness-switch-{harness:?}"),
                            )
                            .id(("harness-toggle", ix))
                            .when(!interactive && !enabled, |el| el.opacity(0.55))
                            .when(interactive, |el| {
                                el.cursor_pointer()
                                    .tab_index(0)
                                    .role(gpui::Role::Switch)
                                    .aria_label(descriptor.name.clone())
                                    .aria_toggled(if enabled {
                                        gpui::Toggled::True
                                    } else {
                                        gpui::Toggled::False
                                    })
                                    .focus_visible(|s| {
                                        s.border_2().border_color(theme.accent).opacity(1.0)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle(harness, !enabled, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        move |this, event: &gpui::KeyDownEvent, _, cx| {
                                            if !event.is_held
                                                && matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                )
                                            {
                                                this.toggle(harness, !enabled, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            }),
                        )
                    });
                div()
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(expanded, |row| {
                        row.child(self.render_agent_details(harness, &theme, cx))
                    })
                    .into_any_element()
            })
            .collect()
    }
    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for HarnessesPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for HarnessesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let embedded = self.embedded;
        let body: gpui::AnyElement = match &self.harnesses {
            Loadable::Idle | Loadable::Loading => widgets::section_card(&theme)
                .when(embedded, |card| card.mt_0())
                .h(px(240.0))
                .items_center()
                .justify_center()
                .child(crate::loaders::ring_spinner(
                    "harnesses-loading",
                    20.0,
                    theme.text_muted,
                ))
                .into_any_element(),
            Loadable::Error(message) => {
                let message = message.clone();
                div()
                    .child(widgets::error_strip(&theme, message))
                    .child(
                        widgets::ghost_action(&theme)
                            .id("harnesses-retry")
                            .mt(px(8.0))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.load(cx);
                                cx.notify();
                            }))
                            .child(SharedString::from("Retry")),
                    )
                    .into_any_element()
            }
            Loadable::Ready(_) => {
                let rows = self.rows(cx);
                widgets::section_card(&theme)
                    .when(embedded, |card| card.mt_0())
                    .children(rows)
                    .when(self.switching, |card| {
                        card.relative()
                            .opacity(0.5)
                            .child(div().absolute().inset_0().occlude())
                    })
                    .into_any_element()
            }
        };
        crate::toast::take_error(&mut self.error, cx);
        if embedded {
            let scrollbar = popover::rail(self, "harnesses-embedded-scrollbar", &theme, cx);
            return div()
                .id("harnesses-embedded-host")
                .relative()
                .size_full()
                .on_hover(cx.listener(Self::on_scroll_hovered))
                .child(
                    crate::edge_fade::edge_faded(
                        16.0,
                        true,
                        true,
                        div()
                            .id("harnesses-embedded")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll.scroll)
                            .child(body),
                    )
                    .fade_overflow_y(&self.scroll.scroll),
                )
                .children(scrollbar)
                .into_any_element();
        }
        let update_error = match &self.updates {
            Loadable::Error(message) => Some(
                div()
                    .child(widgets::error_strip(
                        &theme,
                        format!("Agent updates: {message}"),
                    ))
                    .child(
                        widgets::ghost_action(&theme)
                            .id("harness-updates-retry")
                            .mt(px(8.0))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.load(cx);
                                cx.notify();
                            }))
                            .child("Retry updates"),
                    )
                    .into_any_element(),
            ),
            _ => None,
        };
        let toolbar = self.render_toolbar(&theme, true, cx);

        let scrollbar = popover::rail(self, "harnesses-page-scrollbar", &theme, cx);

        div()
            .id("harnesses-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("harnesses-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .child(widgets::page_header(&theme, "Providers", None))
                                        .child(toolbar),
                                )
                                .children(update_error)
                                .child(body),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .into_any_element()
    }
}

/// The device menu's fallback entry for Cloud's API keys, while Cloud is on
/// but has no computer to keep them on.
pub(crate) const CLOUD_KEYS_LABEL: &str = "Cloud";

/// The first Cloud computer in the device menu's order (registration time,
/// then id), when there is one.
fn first_cloud_computer(state: &crate::state::AppState) -> Option<String> {
    state
        .provider_devices()
        .filter(|device| state.is_cloud_computer(&device.id))
        .min_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        })
        .map(|device| device.id.clone())
        .or_else(|| state.cloud_computer_devices.keys().next().cloned())
}

/// Rows for the account's Cloud computers missing from `listed` (not
/// connected right now), named as the edge lists them.
fn offline_cloud_computers(
    state: &crate::state::AppState,
    listed: &[halterio_proto::Device],
) -> Vec<halterio_proto::Device> {
    state
        .cloud_computer_devices
        .iter()
        .filter(|(id, _)| !listed.iter().any(|d| &d.id == *id))
        .map(|(id, name)| halterio_proto::Device {
            id: id.clone(),
            name: name.clone(),
            platform: "linux".into(),
            last_seen_at: None,
            created_at: None,
            version: None,
            cursor_sdk_version: None,
            capabilities: vec![halterio_proto::capabilities::DIRECT_LINK_HOST.into()],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// A failed run's "Log in" waits for the rows, then opens that agent's
    /// Accounts section (where its sign-in starts).
    #[gpui::test]
    fn sign_in_opens_the_agent_once_its_rows_land(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            super::HarnessesPage::new(state, cx)
        });
        window
            .update(cx, |page, _, cx| {
                page.harnesses = super::Loadable::Loading;
                page.sign_in(None, halterio_proto::HarnessId::Codex, cx);
                assert_eq!(page.expanded_harness, None, "nothing to open yet");
                page.harnesses =
                    super::Loadable::Ready(vec![halterio_engine::registry::HarnessDescriptor {
                        id: halterio_proto::HarnessId::Codex,
                        name: "Codex".into(),
                        supports_steering: false,
                        enforces_sandbox: false,
                        steering_mode: halterio_proto::SteeringMode::TurnBoundary,
                        reasoning_levels: Vec::new(),
                        installed: true,
                        can_install: false,
                        enabled: Some(true),
                        installing: false,
                    }]);
                page.run_pending_sign_in(cx);
                assert_eq!(page.expanded_harness, Some(halterio_proto::HarnessId::Codex));
                assert_eq!(
                    page.accounts_page
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .embedded_harness(),
                    Some(halterio_proto::HarnessId::Codex)
                );
                assert_eq!(page.pending_sign_in, None, "started once");
            })
            .unwrap();
    }

    /// A signed-in state with Cloud on, three devices, and `cc` a Cloud
    /// computer when `computer`.
    fn cloud_state(computer: bool) -> crate::state::AppState {
        let mut state = crate::state::AppState::new();
        state.auth = Some(halterio_proto::AuthState::SignedIn {
            user: halterio_proto::UserProfile {
                id: "user-a".into(),
                email: "user@example.com".into(),
                name: None,
            },
            org_id: Some("org-a".into()),
        });
        state.cloud_status = Some(halterio_proto::CloudStatus {
            state: halterio_proto::CloudState::Ready,
            device_id: Some("cloud-1".into()),
            available: true,
            ..Default::default()
        });
        state.local_device_id = Some("mac".into());
        state.devices = serde_json::from_value(serde_json::json!([
            {"id": "cc", "name": "Cloud computer", "platform": "linux", "lastSeenAt": null},
            {"id": "mac", "name": "Studio", "platform": "macos", "lastSeenAt": null},
            {"id": "pc", "name": "DESKTOP", "platform": "windows", "lastSeenAt": null},
        ]))
        .unwrap();
        if computer {
            state.cloud_computer_devices = [("cc".to_string(), "Cloud computer".to_string())]
                .into_iter()
                .collect();
        }
        state
    }

    /// The device menu lists this account's Cloud computers in a Cloud group
    /// after the other devices; picking one aims the page at it. Their cards
    /// hold the Cloud API keys, so there's no separate entry for them; with
    /// Cloud on and no computer yet, a "Cloud" entry does.
    #[gpui::test]
    fn cloud_computers_are_grouped_under_cloud(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        // The settings header draws the page's toolbar; so does this.
        struct Toolbar(gpui::Entity<super::HarnessesPage>);
        impl gpui::Render for Toolbar {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                let theme = crate::theme::Theme::default();
                self.0
                    .update(cx, |page, cx| page.render_toolbar(&theme, true, cx))
            }
        }
        // Each pick in a fresh window: open the menu, click row `ix` (None
        // when the menu has no such row).
        let mut pick_in = |state: crate::state::AppState, ix: usize| {
            let state = cx.new(|_| state);
            let (toolbar, cx) = cx.add_window_view(|_, cx| {
                Toolbar(cx.new(|cx| super::HarnessesPage::new(state.clone(), cx)))
            });
            cx.update(|window, cx| window.draw(cx).clear());
            let trigger = cx
                .debug_bounds("harnesses-device-switcher")
                .expect("device menu");
            cx.simulate_click(trigger.center(), gpui::Modifiers::default());
            cx.update(|window, cx| window.draw(cx).clear());
            let row = cx.debug_bounds(Box::leak(
                format!("harnesses-device-switcher-option-{ix}").into_boxed_str(),
            ))?;
            cx.simulate_click(row.center(), gpui::Modifiers::default());
            let page = toolbar.read_with(cx, |toolbar, _| toolbar.0.clone());
            Some(page.read_with(cx, |page, _| page.target_device.clone()))
        };
        // A computer that isn't connected right now (a Direct Link host is
        // listed only while it is) is still offered, last.
        let mut offline = cloud_state(true);
        offline.devices.retain(|device| device.id != "cc");
        assert_eq!(pick_in(offline, 2), Some(Some("cc".to_string())));
        let mut pick = |computer: bool, ix: usize| pick_in(cloud_state(computer), ix);
        // Studio (this device), DESKTOP, then Cloud: the computer, and no
        // entry for the keys.
        assert_eq!(pick(true, 2), Some(Some("cc".to_string())));
        assert_eq!(pick(true, 1), Some(Some("pc".to_string())));
        assert_eq!(
            pick(true, 0),
            Some(None),
            "this device needs no passthrough"
        );
        assert_eq!(pick(true, 3), None, "the keys are on the computer's cards");
        // No computer yet: the machine is an ordinary device, and Cloud's
        // keys have their own entry, last.
        assert_eq!(pick(false, 0), Some(Some("cc".to_string())));
        assert_eq!(
            pick(false, 3),
            Some(Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.to_string()))
        );
    }

    /// A Cloud chat's "Log in" with a Cloud computer: its card, with the API
    /// key field open (the keys are what Cloud's helper machines run on).
    #[gpui::test]
    fn cloud_log_in_lands_on_the_cloud_computer(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| cloud_state(true));
            super::HarnessesPage::new(state, cx)
        });
        window
            .update(cx, |page, _, cx| {
                let descriptors =
                    super::Loadable::Ready(vec![halterio_engine::registry::HarnessDescriptor {
                        id: halterio_proto::HarnessId::Codex,
                        name: "Codex".into(),
                        supports_steering: false,
                        enforces_sandbox: false,
                        steering_mode: halterio_proto::SteeringMode::TurnBoundary,
                        reasoning_levels: Vec::new(),
                        installed: true,
                        can_install: false,
                        enabled: Some(true),
                        installing: false,
                    }]);
                page.sign_in(
                    Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.into()),
                    halterio_proto::HarnessId::Codex,
                    cx,
                );
                assert_eq!(page.target_device.as_deref(), Some("cc"));
                page.switching = false;
                page.harnesses = descriptors;
                page.run_pending_sign_in(cx);
                let accounts = page.accounts_page.as_ref().unwrap().read(cx);
                assert_eq!(
                    accounts.adding(),
                    (true, false),
                    "the key field, not a sign-in"
                );
            })
            .unwrap();
    }

    /// A Cloud chat's "Log in" with Cloud on but no computer yet lands on the
    /// Cloud entry, which keeps API keys only: it opens the key field instead
    /// of a sign-in that could only fail.
    #[gpui::test]
    fn cloud_log_in_opens_the_api_key_field(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            super::HarnessesPage::new(state, cx)
        });
        window
            .update(cx, |page, _, cx| {
                let descriptors =
                    super::Loadable::Ready(vec![halterio_engine::registry::HarnessDescriptor {
                        id: halterio_proto::HarnessId::ClaudeCode,
                        name: "Claude Code".into(),
                        supports_steering: false,
                        enforces_sandbox: false,
                        steering_mode: halterio_proto::SteeringMode::TurnBoundary,
                        reasoning_levels: Vec::new(),
                        installed: true,
                        can_install: false,
                        enabled: Some(true),
                        installing: false,
                    }]);
                page.harnesses = descriptors.clone();
                page.sign_in(
                    Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.into()),
                    halterio_proto::HarnessId::ClaudeCode,
                    cx,
                );
                // Cloud's rows land.
                page.switching = false;
                page.harnesses = descriptors.clone();
                page.run_pending_sign_in(cx);
                let accounts = page.accounts_page.as_ref().unwrap().read(cx);
                assert_eq!(accounts.adding(), (true, false));
            })
            .unwrap();
    }

    #[gpui::test]
    fn expanded_agent_preferences_render_inside_the_agent_row(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            super::HarnessesPage::new(state, cx)
        });
        let descriptor = |id, name: &str| halterio_engine::registry::HarnessDescriptor {
            id,
            name: name.into(),
            supports_steering: false,
            enforces_sandbox: false,
            steering_mode: halterio_proto::SteeringMode::TurnBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: false,
            enabled: Some(true),
            installing: false,
        };
        window
            .update(cx, |page, _, cx| {
                page.harnesses = super::Loadable::Ready(vec![
                    descriptor(halterio_proto::HarnessId::ClaudeCode, "Claude Code"),
                    descriptor(halterio_proto::HarnessId::Codex, "Codex"),
                ]);
                page.toggle_agent_details(halterio_proto::HarnessId::ClaudeCode, cx);
                assert_eq!(
                    page.expanded_harness,
                    Some(halterio_proto::HarnessId::ClaudeCode)
                );
                assert_eq!(
                    page.accounts_page
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .embedded_harness(),
                    Some(halterio_proto::HarnessId::ClaudeCode)
                );
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        window
            .update(cx, |page, _, cx| {
                page.toggle_agent_details(halterio_proto::HarnessId::Codex, cx);
                assert_eq!(page.expanded_harness, Some(halterio_proto::HarnessId::Codex));
                assert_eq!(
                    page.accounts_page
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .embedded_harness(),
                    Some(halterio_proto::HarnessId::Codex)
                );
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        // Antigravity signs in through the very same Accounts section.
        window
            .update(cx, |page, _, cx| {
                page.harnesses = super::Loadable::Ready(vec![descriptor(
                    halterio_proto::HarnessId::Antigravity,
                    "Antigravity",
                )]);
                page.toggle_agent_details(halterio_proto::HarnessId::Antigravity, cx);
                assert_eq!(
                    page.accounts_page
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .embedded_harness(),
                    Some(halterio_proto::HarnessId::Antigravity)
                );
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
    }

    /// An install the engine reports (started before this page opened) shows
    /// as running, with its Cancel, while every other Install stays usable;
    /// an installed agent with no account offers its sign-in on the row.
    #[gpui::test]
    fn engine_installs_and_missing_accounts_show_on_the_rows(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use halterio_proto::HarnessId;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let (page, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| crate::state::AppState::new());
            super::HarnessesPage::new(state, cx)
        });
        let descriptor = |id, name: &str, installed, installing| {
            halterio_engine::registry::HarnessDescriptor {
                id,
                name: name.into(),
                supports_steering: false,
                enforces_sandbox: false,
                steering_mode: halterio_proto::SteeringMode::TurnBoundary,
                reasoning_levels: Vec::new(),
                installed,
                can_install: true,
                enabled: Some(installed),
                installing,
            }
        };
        let account = |harness, sign_in_needed| halterio_proto::AgentAccount {
            id: format!("{harness:?}"),
            harness,
            email: None,
            plan_label: None,
            active: true,
            usage_windows: vec![],
            usage_fetched_at: None,
            usage_error: None,
            display_name: None,
            organization: None,
            auth_kind: None,
            switchable: true,
            saved_at: None,
            provider: None,
            sign_in_needed,
            device_login: false,
        };
        page.update(cx, |page, cx| {
            cx.default_global::<super::accounts::AccountsSnapshotCache>().0.insert(
                None,
                halterio_proto::AgentAccountsSnapshot {
                    accounts: vec![
                        account(HarnessId::Codex, false),
                        account(HarnessId::ClaudeCode, true),
                    ],
                    warnings: vec![],
                    project_accounts: vec![],
                },
            );
            page.harnesses = super::Loadable::Ready(vec![
                descriptor(HarnessId::ClaudeCode, "Claude Code", true, false),
                descriptor(HarnessId::Codex, "Codex", true, false),
                descriptor(HarnessId::Antigravity, "Antigravity", true, false),
                descriptor(HarnessId::Hermes, "Hermes", false, true),
                descriptor(HarnessId::Pi, "Pi", false, false),
            ]);
            assert!(page.is_installing(HarnessId::Hermes));
            assert!(!page.is_installing(HarnessId::Pi));
            page.watch_installs(cx);
            assert!(page.install_watch.is_some(), "re-lists until it ends");
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(cx.debug_bounds("harness-cancel-install-Hermes").is_some());
        assert!(cx.debug_bounds("harness-install-Hermes").is_none());
        assert!(cx.debug_bounds("harness-install-Pi").is_some());
        // No account, or only one that needs signing in again: Sign in.
        assert!(cx.debug_bounds("harness-sign-in-Antigravity").is_some());
        assert!(cx.debug_bounds("harness-sign-in-ClaudeCode").is_some());
        assert!(cx.debug_bounds("harness-sign-in-Codex").is_none());
        // Not installed: Install, not Sign in.
        assert!(cx.debug_bounds("harness-sign-in-Pi").is_none());
        // Pi installing from this page alongside Hermes: both rows run, each
        // with its own Cancel (one install used to block every other).
        page.update(cx, |page, _| {
            page.install_tasks.insert(HarnessId::Pi, gpui::Task::ready(()));
            assert!(page.is_installing(HarnessId::Pi));
            assert!(page.is_installing(HarnessId::Hermes));
        });
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(cx.debug_bounds("harness-cancel-install-Pi").is_some());
        assert!(cx.debug_bounds("harness-cancel-install-Hermes").is_some());
        // The install ended without this page: the watch stops.
        page.update(cx, |page, cx| {
            page.install_tasks.clear();
            page.harnesses = super::Loadable::Ready(vec![descriptor(
                HarnessId::Hermes,
                "Hermes",
                true,
                false,
            )]);
            page.watch_installs(cx);
            assert!(page.install_watch.is_none());
        });
    }

    /// Providers opened on Cloud: its two harnesses, no toggles or installs,
    /// and the expanded card's accounts follow the Cloud target.
    #[gpui::test]
    fn cloud_target_shows_accounts_without_device_controls(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(Default::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(crate::theme::Theme::default());
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = crate::state::AppState::new();
                state.cloud_status = Some(halterio_proto::CloudStatus {
                    state: halterio_proto::CloudState::Ready,
                    device_id: Some("cloud-1".into()),
                    available: true,
                    ..Default::default()
                });
                state
            });
            let mut page = super::HarnessesPage::new(state, cx);
            page.set_target_device(Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.into()), cx);
            page
        });
        let descriptor = |id, name: &str| halterio_engine::registry::HarnessDescriptor {
            id,
            name: name.into(),
            supports_steering: false,
            enforces_sandbox: false,
            steering_mode: halterio_proto::SteeringMode::TurnBoundary,
            reasoning_levels: Vec::new(),
            installed: true,
            can_install: true,
            enabled: Some(true),
            installing: false,
        };
        window
            .update(cx, |page, _, cx| {
                assert!(page.targets_cloud());
                assert!(!page.supports_updates(cx), "Cloud has no harness updates");
                page.harnesses = super::Loadable::Ready(vec![
                    descriptor(halterio_proto::HarnessId::ClaudeCode, "Claude Code"),
                    descriptor(halterio_proto::HarnessId::Codex, "Codex"),
                ]);
                page.toggle_agent_details(halterio_proto::HarnessId::Codex, cx);
                assert!(page.accounts_page.is_some());
                // Rows count each provider's accounts from the shared list
                // (drawn below: "1 account" for Claude, "No account" for Codex).
                let account: halterio_proto::AgentAccount =
                    serde_json::from_value(serde_json::json!({
                        "id": "a", "harness": "claude-code", "email": "a@example.com",
                        "planLabel": null, "active": true
                    }))
                    .unwrap();
                cx.default_global::<crate::settings::accounts::AccountsSnapshotCache>()
                    .0
                    .insert(
                        Some(halterio_proto::CLOUD_ACCOUNTS_DEVICE.into()),
                        halterio_proto::AgentAccountsSnapshot {
                            project_accounts: Vec::new(),
                            accounts: vec![account],
                            warnings: Vec::new(),
                        },
                    );
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear())
            .unwrap();
        window
            .update(cx, |page, _, cx| {
                page.set_target_device(None, cx);
                assert!(!page.targets_cloud());
            })
            .unwrap();
    }
}

#[cfg(test)]
#[test]
fn account_counts_read_naturally() {
    assert_eq!(account_count_label(1), "1 account");
    assert_eq!(account_count_label(3), "3 accounts");
}

#[cfg(test)]
#[test]
fn install_visibility_and_hint_follow_target_capabilities() {
    for id in [
        HarnessId::Antigravity,
        HarnessId::Codex,
        HarnessId::Opencode,
        HarnessId::ClaudeCode,
        HarnessId::Cursor,
        HarnessId::Pi,
        HarnessId::Grok,
        HarnessId::Hermes,
        HarnessId::Devin,
        HarnessId::Copilot,
        HarnessId::OhMyPi,
        HarnessId::Mock,
    ] {
        for installed in [false, true] {
            for available in [false, true] {
                assert_eq!(
                    offers_install(id, installed, available),
                    id != HarnessId::Mock && !installed && available
                );
            }
        }
    }
    assert_eq!(cli_name(HarnessId::Antigravity), "Antigravity");
    assert_eq!(
        install_hint(HarnessId::Antigravity, false, true),
        "Install Antigravity to enable"
    );
    assert!(
        install_hint(HarnessId::Antigravity, false, false).contains("Antigravity CLI")
    );
}

#[cfg(test)]
#[test]
fn install_phase_copy_and_cancel_target_match_install() {
    assert_eq!(install_label("Claude Code"), "Installing Claude Code…");
    assert_eq!(install_label("Pi"), "Installing Pi…");
    for target in [None, Some("remote-device".to_string())] {
        let params = install_params(HarnessId::Pi, &target);
        assert_eq!(params["harness"], "pi");
        assert_eq!(
            params["targetDeviceId"],
            serde_json::to_value(&target).unwrap()
        );
    }
    assert_eq!(
        install_hint(HarnessId::Codex, false, false),
        "Install the codex CLI to enable. Install with `npm install -g @openai/codex`"
    );
    assert!(
        install_hint(HarnessId::Codex, true, false)
            .starts_with("codex CLI not installed — turn it off or install it.")
    );
}
