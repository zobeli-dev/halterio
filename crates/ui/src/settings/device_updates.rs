//! Settings → Devices → Updates (plan item T15): every computer's Halterio
//! version and its agents' pending updates, with one "Update all".
//!
//! Each online computer is read through the engine's own streams with
//! `targetDeviceId`: `UpdateStatus` (the app) and `WatchHarnessUpdates` (the
//! agents). The streams are opened when the page renders and dropped once it
//! hasn't rendered for [`VIEWED_WITHIN`]; nothing is read while Settings is
//! closed.
//!
//! "Update all" applies every agent update that can be applied and the app
//! update on computers whose install can be updated from elsewhere (a managed
//! install run as a service, or a desktop app whose engine is new enough to
//! install it: `UpdateStatus.remoteApply`). Older desktop apps are updated on
//! that computer, by a relaunch there. An app update restarts the
//! engine, which stops running sessions, so a computer with a running turn is
//! skipped unless the person confirms; agent updates wait for the current run
//! on their own (`WaitingForIdle`) and always go. Offline computers are listed
//! as skipped. Cloud computers update on their own path and aren't listed.
//!
//! `ApplyHarnessUpdate` answers only once the update is done, which for an
//! agent with a running turn is when that turn ends. "Update all" doesn't wait
//! for that: an agent whose stream says `WaitingForIdle` (or that hasn't
//! answered within [`AGENT_WAIT`] without installing) is reported as waiting,
//! and the app update goes ahead. An install in progress is waited for, up to
//! [`AGENT_INSTALL_CAP`], so a restart doesn't cut it off.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use chrono::Utc;
use gpui::{AnyElement, Context, Entity, SharedString, Task, Window, div, prelude::*, px};
use halterio_proto::{HarnessId, HarnessUpdatePhase as Phase, HarnessUpdateStatus};
use halterio_rpc::{RpcError, methods};
use halterio_update::UpdateStatus;

use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// The page counts as open while it rendered this recently.
const VIEWED_WITHIN: Duration = Duration::from_secs(10);

/// How long "Update all" waits for an agent update that neither answers nor
/// shows progress before it reports it as waiting there.
const AGENT_WAIT: Duration = Duration::from_secs(30);

/// The longest "Update all" waits for agent installs in progress.
const AGENT_INSTALL_CAP: Duration = Duration::from_secs(10 * 60);

/// How often "Update all" looks at the agents' streams while it waits.
const AGENT_POLL: Duration = Duration::from_secs(1);

/// What the app update on one computer can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppAction {
    /// Up to date, or nothing known yet.
    None,
    /// "Update all" installs it there (a managed install run as a service,
    /// or a desktop app whose engine installs it).
    Apply,
    /// An older desktop app elsewhere: updated by a relaunch on that computer.
    OnThatComputer,
    /// This computer's app: the sidebar's "Restart to update".
    FromSidebar,
}

/// How "Update all" went on one computer.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Updating,
    /// `agents` agent updates applied; `waiting` agent updates still going
    /// on there (most often waiting for the current run); `app` the version
    /// the app is restarting into; `held` when the app update was held back
    /// because a session was running.
    Done {
        agents: usize,
        waiting: usize,
        app: Option<String>,
        held: bool,
    },
    Offline,
    Failed(String),
}

/// One computer as the section shows it.
#[derive(Clone, Debug, Default)]
pub struct DeviceRow {
    pub device_id: String,
    pub name: String,
    pub local: bool,
    pub online: bool,
    /// A turn is running there, or waiting on an answer.
    pub busy: bool,
    pub app: Option<UpdateStatus>,
    pub agents: Vec<HarnessUpdateStatus>,
}

impl DeviceRow {
    pub fn app_action(&self) -> AppAction {
        match &self.app {
            Some(app) if app.update_available => {
                // This computer's engine is this app's: its own strip
                // restarts both. Since remote engine updates a desktop
                // app's engine elsewhere installs remotely too.
                if self.local {
                    AppAction::FromSidebar
                } else if app.remote_apply {
                    AppAction::Apply
                } else {
                    AppAction::OnThatComputer
                }
            }
            _ => AppAction::None,
        }
    }

    /// The agents "Update all" updates here.
    pub fn agent_updates(&self) -> Vec<HarnessId> {
        self.agents
            .iter()
            .filter(|status| status.phase == Phase::Available && status.can_apply)
            .map(|status| status.harness)
            .collect()
    }

    /// "Halterio 0.7.0", then what is known about a newer one.
    pub fn app_fragments(&self) -> Vec<String> {
        if !self.online {
            return vec!["Offline".into()];
        }
        let Some(app) = &self.app else {
            return Vec::new();
        };
        let mut parts = vec![widgets::halterio_version(&app.current_version)];
        match (self.app_action(), app.latest_version.as_deref()) {
            (AppAction::None, Some(_)) => parts.push("Up to date".into()),
            (AppAction::None, None) => {}
            (action, latest) => {
                parts.push(match latest {
                    Some(latest) => format!("{latest} available"),
                    None => "Update available".into(),
                });
                match action {
                    AppAction::OnThatComputer => parts.push("Update on that computer".into()),
                    AppAction::FromSidebar => {
                        parts.push("Restart to update from the sidebar".into())
                    }
                    _ => {}
                }
            }
        }
        parts
    }

    /// One fragment per agent with something to say.
    pub fn agent_fragments(&self) -> Vec<String> {
        self.agents
            .iter()
            .filter(|status| status.show_update_notice())
            .map(|status| {
                let name = crate::automations::harness_label(status.harness);
                match status.phase {
                    Phase::Available => match (&status.installed_version, &status.latest_version) {
                        (Some(installed), Some(latest)) => format!("{name} {installed} → {latest}"),
                        (_, Some(latest)) => format!("{name} {latest} available"),
                        _ => format!("{name} update available"),
                    },
                    Phase::WaitingForIdle => format!("{name} waits for the current run"),
                    Phase::Updated => format!("{name} updated"),
                    Phase::Failed => format!("{name} couldn’t update"),
                    _ => format!("{name} updating…"),
                }
            })
            .collect()
    }
}

/// What "Update all" does on one computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub device_id: String,
    pub agents: Vec<HarnessId>,
    pub app: bool,
    /// The app update was held back: a session is running there.
    pub held: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Computers that are offline, skipped.
    pub offline: Vec<String>,
}

impl Plan {
    /// Computers whose app update waits on confirmation.
    pub fn held(&self) -> Vec<&str> {
        self.steps
            .iter()
            .filter(|step| step.held)
            .map(|step| step.device_id.as_str())
            .collect()
    }
}

/// "Update all" over `rows`: agent updates everywhere they can be applied,
/// app updates where they can be applied from here, and with
/// `include_busy` false, no app update where a session is running.
pub fn plan(rows: &[DeviceRow], include_busy: bool) -> Plan {
    let mut plan = Plan::default();
    for row in rows {
        if !row.online {
            plan.offline.push(row.device_id.clone());
            continue;
        }
        let agents = row.agent_updates();
        let wants_app = row.app_action() == AppAction::Apply;
        let held = wants_app && row.busy && !include_busy;
        let app = wants_app && !held;
        if agents.is_empty() && !app && !held {
            continue;
        }
        plan.steps.push(Step {
            device_id: row.device_id.clone(),
            agents,
            app,
            held,
        });
    }
    plan
}

/// A computer's streams, kept while the page shows.
#[derive(Default)]
struct Watched {
    app: Option<UpdateStatus>,
    agents: Vec<HarnessUpdateStatus>,
    _app_watch: Option<Task<()>>,
    _agents_watch: Option<Task<()>>,
}

pub struct DeviceUpdatesSection {
    state: Entity<AppState>,
    /// The engine connection the streams in `watched` run on.
    watch_engine: Option<crate::state::EngineHandle>,
    watched: BTreeMap<String, Watched>,
    outcomes: BTreeMap<String, Outcome>,
    /// "Update all" waits on this: computers with a running session whose
    /// app update would stop it.
    confirm: Option<Vec<String>>,
    viewed_at: Option<Instant>,
    reaper: Option<Task<()>>,
    runs: Vec<Task<()>>,
}

impl DeviceUpdatesSection {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            watch_engine: None,
            watched: BTreeMap::new(),
            outcomes: BTreeMap::new(),
            confirm: None,
            viewed_at: None,
            reaper: None,
            runs: Vec::new(),
        }
    }

    /// Fixtures: show `device` with these statuses, without an engine.
    pub fn fixture(
        &mut self,
        device: &str,
        app: Option<UpdateStatus>,
        agents: Vec<HarnessUpdateStatus>,
        outcome: Option<Outcome>,
        cx: &mut Context<Self>,
    ) {
        let watched = self.watched.entry(device.to_string()).or_default();
        watched.app = app;
        watched.agents = agents;
        if let Some(outcome) = outcome {
            self.outcomes.insert(device.to_string(), outcome);
        }
        cx.notify();
    }

    /// Fixtures: the question "Update all" asks when sessions run on
    /// `devices`.
    pub fn fixture_confirm(&mut self, devices: Vec<String>, cx: &mut Context<Self>) {
        self.confirm = Some(devices);
        cx.notify();
    }

    /// The computers listed: this one first, then every other one that
    /// isn't a Cloud computer, online or not.
    pub fn rows(&self, cx: &gpui::App) -> Vec<DeviceRow> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let local = local_id(state);
        let mut ids: Vec<(String, String)> = Vec::new();
        if let Some(local) = &local {
            let name = state
                .device_name(local)
                .unwrap_or("This computer")
                .to_string();
            ids.push((local.clone(), name));
        }
        for device in state.listed_devices() {
            if Some(&device.id) == local.as_ref() || crate::cloud::is_cloud(device) {
                continue;
            }
            ids.push((device.id.clone(), device.name.clone()));
        }
        ids.into_iter()
            .map(|(id, name)| {
                let watched = self.watched.get(&id);
                DeviceRow {
                    local: Some(&id) == local.as_ref(),
                    online: state.device_online(&id, now),
                    busy: state.sessions.iter().any(|session| {
                        session.device_id == id
                            && matches!(
                                session.status,
                                halterio_proto::SessionStatus::Working
                                    | halterio_proto::SessionStatus::AwaitingInput
                            )
                    }),
                    app: watched.and_then(|w| w.app.clone()),
                    agents: watched.map(|w| w.agents.clone()).unwrap_or_default(),
                    device_id: id,
                    name,
                }
            })
            .collect()
    }

    /// The page rendered: open the streams of computers that came online,
    /// drop those that went away, and keep them until the page stops
    /// rendering.
    pub fn viewed(&mut self, cx: &mut Context<Self>) {
        self.viewed_at = Some(cx.background_executor().now());
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let wanted: BTreeMap<String, bool> = {
            let state = self.state.read(cx);
            let now = Utc::now();
            let local = local_id(state);
            local
                .iter()
                .cloned()
                .chain(
                    state
                        .listed_devices()
                        .filter(|d| !crate::cloud::is_cloud(d) && Some(&d.id) != local.as_ref())
                        .map(|d| d.id.clone()),
                )
                .filter(|id| state.device_online(id, now))
                .map(|id| {
                    let agents = state
                        .device_supports(&id, halterio_proto::capabilities::HARNESS_UPDATES_V1);
                    (id, agents)
                })
                .collect()
        };
        // The engine reconnected: streams on the old connection say nothing
        // any more, open them again on this one.
        if self
            .watch_engine
            .as_ref()
            .is_some_and(|old| !old.same_connection(&engine))
        {
            self.watched.clear();
        }
        self.watch_engine = Some(engine.clone());
        // Offline: forget the streams, keep nothing that would pass as live.
        self.watched.retain(|id, _| wanted.contains_key(id));
        // A report that stopped being true goes: a computer back online, or
        // one that now runs the version it was restarting into.
        let watched = &self.watched;
        self.outcomes.retain(|id, outcome| match outcome {
            Outcome::Offline => !wanted.contains_key(id),
            Outcome::Done {
                app: Some(version), ..
            } => watched
                .get(id)
                .and_then(|w| w.app.as_ref())
                .is_none_or(|app| &app.current_version != version),
            _ => true,
        });
        for (id, agents) in wanted {
            let watched = self.watched.entry(id.clone()).or_default();
            if watched._app_watch.is_none() {
                watched._app_watch = Some(watch(
                    engine.clone(),
                    methods::UPDATE_STATUS,
                    id.clone(),
                    cx,
                    |watched, value| {
                        serde_json::from_value::<UpdateStatus>(value)
                            .map(|status| watched.app = Some(status))
                            .is_ok()
                    },
                ));
            }
            if agents && watched._agents_watch.is_none() {
                watched._agents_watch = Some(watch(
                    engine.clone(),
                    methods::WATCH_HARNESS_UPDATES,
                    id,
                    cx,
                    |watched, value| {
                        serde_json::from_value::<Vec<HarnessUpdateStatus>>(value)
                            .map(|rows| watched.agents = rows)
                            .is_ok()
                    },
                ));
            }
        }
        if self.reaper.is_none() {
            self.reaper = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(VIEWED_WITHIN).await;
                    let gone = this.update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        let stale = this
                            .viewed_at
                            .is_none_or(|at| now.saturating_duration_since(at) > VIEWED_WITHIN);
                        if stale {
                            this.watched.clear();
                            this.watch_engine = None;
                            // Reports belong to the visit that made them.
                            this.outcomes
                                .retain(|_, outcome| *outcome == Outcome::Updating);
                            this.reaper = None;
                        }
                        stale
                    });
                    if gone.unwrap_or(true) {
                        return;
                    }
                }
            }));
        }
    }

    /// "Update all". With `include_busy` false, a computer with a running
    /// session and an app update first asks.
    pub fn update_all(&mut self, include_busy: bool, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let plan = plan(&rows, include_busy);
        let held: Vec<String> = plan.held().into_iter().map(str::to_string).collect();
        if !held.is_empty() && self.confirm.is_none() {
            self.confirm = Some(held);
            cx.notify();
            return;
        }
        self.confirm = None;
        for id in &plan.offline {
            self.outcomes.insert(id.clone(), Outcome::Offline);
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            cx.notify();
            return;
        };
        let names: BTreeMap<String, String> = rows
            .iter()
            .map(|row| (row.device_id.clone(), row.name.clone()))
            .collect();
        for step in plan.steps {
            if step.agents.is_empty() && !step.app {
                // Only a held app update: say so.
                self.outcomes.insert(
                    step.device_id.clone(),
                    Outcome::Done {
                        agents: 0,
                        waiting: 0,
                        app: None,
                        held: true,
                    },
                );
                continue;
            }
            self.outcomes
                .insert(step.device_id.clone(), Outcome::Updating);
            let engine = engine.clone();
            let name = names
                .get(&step.device_id)
                .cloned()
                .unwrap_or_else(|| step.device_id.clone());
            self.runs.push(cx.spawn(async move |this, cx| {
                let outcome = run_step(this.clone(), cx, &engine, &step, &name).await;
                this.update(cx, |this, cx| {
                    this.outcomes.insert(step.device_id.clone(), outcome);
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    /// "Skip those": run without the held app updates.
    fn skip_busy(&mut self, cx: &mut Context<Self>) {
        self.confirm = Some(Vec::new());
        // `Some` marks the question answered; the plan holds them back.
        self.update_all(false, cx);
    }

    fn update_anyway(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        self.update_all(true, cx);
    }

    fn cancel_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        cx.notify();
    }

    fn render_row(
        &self,
        theme: &Theme,
        ix: usize,
        row: &DeviceRow,
        outcome: Option<&Outcome>,
    ) -> AnyElement {
        let line = |fragments: Vec<String>| {
            (!fragments.is_empty()).then(|| {
                widgets::meta_line(
                    theme,
                    fragments
                        .into_iter()
                        .map(|text| div().child(SharedString::from(text)).into_any_element())
                        .collect(),
                )
            })
        };
        let outcome_line = outcome.map(|outcome| {
            let (text, color) = match outcome {
                Outcome::Updating => ("Updating…".to_string(), theme.text_muted),
                Outcome::Offline => ("Skipped: offline".to_string(), theme.text_muted),
                Outcome::Failed(message) => (message.clone(), theme.warning_muted),
                Outcome::Done {
                    agents,
                    waiting,
                    app,
                    held,
                } => {
                    let mut parts = Vec::new();
                    if *agents > 0 {
                        parts.push(if *agents == 1 {
                            "Agent updated".to_string()
                        } else {
                            format!("{agents} agents updated")
                        });
                    }
                    if *waiting > 0 {
                        parts.push(if *waiting == 1 {
                            "Agent update waits for the current run".to_string()
                        } else {
                            format!("{waiting} agent updates wait for the current run")
                        });
                    }
                    if let Some(version) = app {
                        parts.push(format!("Halterio {version} installed, restarting"));
                    }
                    if *held {
                        parts.push("Halterio skipped: a session is running".into());
                    }
                    (parts.join(" · "), theme.success_muted)
                }
            };
            div()
                .mt(px(2.0))
                .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                .line_height(crate::typography::ui_rems(16.0))
                .text_color(color)
                .child(SharedString::from(text))
        });
        widgets::card_row(theme, ix == 0)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(theme, row.name.clone()))
                    .children(line(row.app_fragments()))
                    .children(line(row.agent_fragments()))
                    .children(outcome_line),
            )
            .into_any_element()
    }
}

/// This computer: the registry's id, or the attached engine's before its
/// row arrives.
fn local_id(state: &AppState) -> Option<String> {
    state
        .local_device_id
        .clone()
        .or_else(|| state.engine().map(|e| e.engine_info().device_id.clone()))
}

/// One computer's stream into its [`Watched`], retried with backoff while
/// the page shows. `apply` returns false for a value it can't read.
fn watch(
    engine: crate::state::EngineHandle,
    method: &'static str,
    device: String,
    cx: &mut Context<DeviceUpdatesSection>,
    apply: fn(&mut Watched, serde_json::Value) -> bool,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut retry = 1;
        loop {
            let result = engine
                .client()
                .subscribe_checked(method, serde_json::json!({ "targetDeviceId": device }))
                .await;
            match result {
                Ok(mut stream) => {
                    while let Some(value) = stream.recv().await {
                        let kept = this.update(cx, |this, cx| {
                            if let Some(watched) = this.watched.get_mut(&device)
                                && apply(watched, value)
                            {
                                cx.notify();
                            }
                        });
                        if kept.is_err() {
                            return;
                        }
                        retry = 1;
                    }
                }
                // An engine without the stream never will have it.
                Err(RpcError::UnknownMethod(_)) => return,
                Err(error) => tracing::debug!(%device, method, %error, "update watch failed"),
            }
            cx.background_executor()
                .timer(Duration::from_secs(retry))
                .await;
            retry = (retry * 2).min(15);
        }
    })
}

/// Agents first, then the app, whose restart ends the computer's engine.
///
/// The agent updates go out together. `ApplyHarnessUpdate` answers when the
/// update is done, which for an agent with a running turn is when that turn
/// ends (possibly after the forward deadline). So the step stops waiting for
/// an agent once its stream says `WaitingForIdle`, or after [`AGENT_WAIT`]
/// without install progress, and counts it as waiting; the engine there keeps
/// the update and applies it when the run ends. Installs in progress are
/// waited for, up to [`AGENT_INSTALL_CAP`].
async fn run_step(
    this: gpui::WeakEntity<DeviceUpdatesSection>,
    cx: &mut gpui::AsyncApp,
    engine: &crate::state::EngineHandle,
    step: &Step,
    name: &str,
) -> Outcome {
    use std::cell::RefCell;
    use std::rc::Rc;

    type Slot = Option<Result<serde_json::Value, RpcError>>;
    let client = engine.client();
    let slots: Rc<RefCell<Vec<Slot>>> =
        Rc::new(RefCell::new(step.agents.iter().map(|_| None).collect()));
    let calls: Vec<_> = step
        .agents
        .iter()
        .enumerate()
        .map(|(ix, harness)| {
            let engine = engine.clone();
            let slots = slots.clone();
            let params =
                serde_json::json!({ "harness": harness, "targetDeviceId": step.device_id });
            async move {
                let result = engine
                    .client()
                    .call(methods::APPLY_HARNESS_UPDATE, params)
                    .await;
                slots.borrow_mut()[ix] = Some(result);
            }
        })
        .collect();
    // Kept running past this step when an agent waits: its late answer is
    // dropped, the agent's stream shows how it ends.
    let mut agents_task = cx.spawn(async move |_| {
        futures::future::join_all(calls).await;
    });
    let started = cx.background_executor().now();
    loop {
        let pending: Vec<HarnessId> = {
            let slots = slots.borrow();
            step.agents
                .iter()
                .zip(slots.iter())
                .filter(|(_, slot)| slot.is_none())
                .map(|(harness, _)| *harness)
                .collect()
        };
        if pending.is_empty() {
            break;
        }
        let phases: Vec<Option<Phase>> = this
            .read_with(cx, |this, _| {
                let agents = this
                    .watched
                    .get(&step.device_id)
                    .map(|w| w.agents.as_slice())
                    .unwrap_or_default();
                pending
                    .iter()
                    .map(|harness| {
                        agents
                            .iter()
                            .find(|status| status.harness == *harness)
                            .map(|status| status.phase)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let waiting_for_run = !phases.is_empty()
            && phases
                .iter()
                .all(|phase| *phase == Some(Phase::WaitingForIdle));
        let installing = phases.iter().any(|phase| {
            matches!(
                phase,
                Some(Phase::Preparing | Phase::Downloading | Phase::Installing | Phase::Verifying)
            )
        });
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(started);
        if waiting_for_run || elapsed >= AGENT_INSTALL_CAP || (!installing && elapsed >= AGENT_WAIT)
        {
            break;
        }
        let tick = cx.background_executor().timer(AGENT_POLL);
        futures::future::select(&mut agents_task, tick).await;
    }
    let mut agents = 0;
    let mut waiting = 0;
    let results: Vec<Slot> = slots.borrow_mut().iter_mut().map(Option::take).collect();
    for (harness, slot) in step.agents.iter().zip(results) {
        match slot {
            Some(Ok(_)) => agents += 1,
            None => waiting += 1,
            Some(Err(error)) => {
                agents_task.detach();
                return Outcome::Failed(crate::user_error::rpc(
                    &format!(
                        "update {} on {name}",
                        crate::automations::harness_label(*harness)
                    ),
                    &error,
                ));
            }
        }
    }
    agents_task.detach();
    let mut app = None;
    if step.app {
        match client
            .call(
                methods::APPLY_UPDATE,
                serde_json::json!({ "targetDeviceId": step.device_id }),
            )
            .await
        {
            Ok(reply) => {
                app = Some(
                    reply["version"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| "update".into()),
                )
            }
            Err(error) => {
                return Outcome::Failed(crate::user_error::rpc(
                    &format!("update Halterio on {name}"),
                    &error,
                ));
            }
        }
    }
    Outcome::Done {
        agents,
        waiting,
        app,
        held: step.held,
    }
}

impl Render for DeviceUpdatesSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let rows = self.rows(cx);
        if rows.is_empty() {
            return div().id("device-updates");
        }
        let pending = plan(&rows, true);
        let count = pending
            .steps
            .iter()
            .map(|step| step.agents.len() + usize::from(step.app))
            .sum::<usize>();
        let running = self
            .outcomes
            .values()
            .any(|outcome| *outcome == Outcome::Updating);
        let summary = if running {
            "Updating…".to_string()
        } else if count == 0 {
            "Nothing to update from here".to_string()
        } else {
            let computers = pending.steps.len();
            format!(
                "{count} update{} on {computers} computer{}",
                if count == 1 { "" } else { "s" },
                if computers == 1 { "" } else { "s" },
            )
        };
        let enabled = count > 0 && !running && self.confirm.is_none();
        let header = widgets::card_row(&theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(summary)),
            )
            .child(
                widgets::text_action(&theme, widgets::ActionTone::Filled, "Update all")
                    .id("device-updates-all")
                    .flex_none()
                    .role(gpui::Role::Button)
                    .aria_label("Update Halterio and agents on every computer")
                    .when(!enabled, |el| el.opacity(0.45).cursor_default())
                    .when(enabled, |el| {
                        el.tab_index(0)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|this, _, _, cx| this.update_all(false, cx)))
                    }),
            );
        let confirm = self
            .confirm
            .as_ref()
            .filter(|held| !held.is_empty())
            .map(|held| {
                let names: Vec<String> = rows
                    .iter()
                    .filter(|row| held.contains(&row.device_id))
                    .map(|row| row.name.clone())
                    .collect();
                widgets::card_row(&theme, false)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.0))
                            .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
                            .line_height(crate::typography::ui_rems(16.0))
                            .text_color(theme.warning_muted)
                            .child(SharedString::from(format!(
                                "A session is running on {}. Updating Halterio there restarts it \
                             and stops the session.",
                                join_names(&names)
                            ))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                widgets::text_action(&theme, widgets::ActionTone::Quiet, "Cancel")
                                    .id("device-updates-cancel")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.cancel_confirm(cx)),
                                    ),
                            )
                            .child(
                                widgets::text_action(
                                    &theme,
                                    widgets::ActionTone::Quiet,
                                    "Skip those",
                                )
                                .id("device-updates-skip")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(|this, _, _, cx| this.skip_busy(cx))),
                            )
                            .child(
                                widgets::text_action(
                                    &theme,
                                    widgets::ActionTone::Filled,
                                    "Update anyway",
                                )
                                .id("device-updates-anyway")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(|this, _, _, cx| this.update_anyway(cx))),
                            ),
                    )
            });
        let mut card = widgets::section_card(&theme)
            .mt(px(8.0))
            .child(header)
            .children(confirm);
        for row in &rows {
            card = card.child(self.render_row(&theme, 1, row, self.outcomes.get(&row.device_id)));
        }
        div()
            .id("device-updates")
            .flex()
            .flex_col()
            .child(widgets::section_label(&theme, "Updates").mt(px(32.0)))
            .child(card)
    }
}

/// "Studio", "Studio and Mac mini", "Studio, Mac mini and Server".
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn app(current: &str, latest: Option<&str>, remote_apply: bool) -> UpdateStatus {
        UpdateStatus {
            current_version: current.into(),
            latest_version: latest.map(str::to_string),
            update_available: latest.is_some_and(|l| l != current),
            checked_at: Some(1),
            error: None,
            remote_apply,
            remote_apply_blocker: None,
            installed_version: None,
        }
    }

    fn agent(harness: HarnessId, phase: Phase, can_apply: bool) -> HarnessUpdateStatus {
        HarnessUpdateStatus {
            harness,
            installed_version: Some("1.0".into()),
            latest_version: Some("1.1".into()),
            channel: None,
            source: Default::default(),
            policy: Default::default(),
            phase,
            progress: None,
            checked_at: None,
            error: None,
            can_apply,
            manual_command: None,
        }
    }

    fn row(id: &str) -> DeviceRow {
        DeviceRow {
            device_id: id.into(),
            name: id.into(),
            online: true,
            ..Default::default()
        }
    }

    #[test]
    fn the_app_line_says_where_an_update_can_be_applied() {
        let mut server = row("server");
        server.app = Some(app("0.7.0", Some("0.7.1"), true));
        assert_eq!(server.app_action(), AppAction::Apply);
        assert_eq!(
            server.app_fragments(),
            ["Halterio 0.7.0", "0.7.1 available"]
        );

        let mut studio = row("studio");
        studio.app = Some(app("0.7.0", Some("0.7.1"), false));
        assert_eq!(studio.app_action(), AppAction::OnThatComputer);
        assert_eq!(studio.app_fragments()[2], "Update on that computer");

        let mut here = studio.clone();
        here.local = true;
        assert_eq!(here.app_action(), AppAction::FromSidebar);

        let mut current = row("current");
        current.app = Some(app("0.7.1", Some("0.7.1"), true));
        assert_eq!(current.app_action(), AppAction::None);
        assert_eq!(current.app_fragments(), ["Halterio 0.7.1", "Up to date"]);

        let mut gone = studio.clone();
        gone.online = false;
        assert_eq!(gone.app_fragments(), ["Offline"]);
    }

    #[test]
    fn agents_read_as_versions_and_progress() {
        let mut studio = row("studio");
        studio.agents = vec![
            agent(HarnessId::ClaudeCode, Phase::Available, true),
            agent(HarnessId::Codex, Phase::Installing, true),
            agent(HarnessId::Cursor, Phase::Current, true),
            agent(HarnessId::Pi, Phase::Available, false),
        ];
        assert_eq!(
            studio.agent_fragments(),
            ["Claude Code 1.0 → 1.1", "Codex updating…", "Pi 1.0 → 1.1"]
        );
        assert_eq!(studio.agent_updates(), [HarnessId::ClaudeCode]);
    }

    #[test]
    fn update_all_skips_offline_computers_and_holds_busy_app_updates() {
        let mut server = row("server");
        server.app = Some(app("0.7.0", Some("0.7.1"), true));
        server.busy = true;
        server.agents = vec![agent(HarnessId::Codex, Phase::Available, true)];
        let mut desktop = row("desktop");
        desktop.app = Some(app("0.7.0", Some("0.7.1"), false));
        desktop.agents = vec![agent(HarnessId::ClaudeCode, Phase::Available, true)];
        let mut idle = row("idle");
        idle.app = Some(app("0.7.0", Some("0.7.1"), true));
        let mut offline = row("offline");
        offline.online = false;
        offline.agents = vec![agent(HarnessId::Codex, Phase::Available, true)];
        let rows = [server, desktop, idle, offline];

        let careful = plan(&rows, false);
        assert_eq!(careful.offline, ["offline"]);
        assert_eq!(
            careful.steps,
            [
                Step {
                    device_id: "server".into(),
                    agents: vec![HarnessId::Codex],
                    app: false,
                    held: true,
                },
                // A desktop app is never updated from here.
                Step {
                    device_id: "desktop".into(),
                    agents: vec![HarnessId::ClaudeCode],
                    app: false,
                    held: false,
                },
                Step {
                    device_id: "idle".into(),
                    agents: vec![],
                    app: true,
                    held: false,
                },
            ]
        );
        assert_eq!(careful.held(), ["server"]);
        let anyway = plan(&rows, true);
        assert!(anyway.steps[0].app && !anyway.steps[0].held);
        assert!(anyway.held().is_empty());
    }

    struct Wire {
        runtime: tokio::runtime::Runtime,
        requests: tokio::sync::mpsc::Receiver<String>,
        replies: tokio::sync::mpsc::Sender<String>,
    }

    impl Wire {
        fn requests(&mut self, cx: &mut gpui::TestAppContext) -> Vec<serde_json::Value> {
            cx.run_until_parked();
            let mut found = Vec::new();
            while let Ok(text) = self.requests.try_recv() {
                found.push(serde_json::from_str(&text).unwrap());
            }
            found
        }

        fn reply(
            &self,
            request: &serde_json::Value,
            frame: serde_json::Value,
            cx: &mut gpui::TestAppContext,
        ) {
            let mut frame = frame;
            frame["id"] = request["id"].clone();
            let replies = self.replies.clone();
            self.runtime.block_on(async move {
                replies.send(frame.to_string()).await.unwrap();
                tokio::task::yield_now().await;
            });
            cx.run_until_parked();
        }
    }

    fn device(id: &str, seconds_ago: i64) -> halterio_proto::Device {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": id,
            "platform": "linux",
            "lastSeenAt": Utc::now() - chrono::TimeDelta::seconds(seconds_ago),
            "capabilities": [halterio_proto::capabilities::HARNESS_UPDATES_V1],
        }))
        .unwrap()
    }

    fn of<'a>(
        requests: &'a [serde_json::Value],
        method: &str,
        device: &str,
    ) -> &'a serde_json::Value {
        requests
            .iter()
            .find(|r| r["method"] == method && r["params"]["targetDeviceId"] == device)
            .unwrap_or_else(|| panic!("no {method} to {device} in {requests:?}"))
    }

    /// The fan-out against a fake engine: it reads every online computer,
    /// asks before restarting a busy one, and reports per computer.
    #[gpui::test]
    fn update_all_fans_out_and_reports_per_computer(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (out, requests) = tokio::sync::mpsc::channel(64);
        let (replies, inbound) = tokio::sync::mpsc::channel(64);
        let engine = {
            let _guard = runtime.enter();
            crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(out, inbound))
        };
        let mut wire = Wire {
            runtime,
            requests,
            replies,
        };
        let _guard = wire.runtime.enter();
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state.local_device_id = Some("local".into());
            state.devices = vec![
                device("local", 0),
                device("server", 5),
                device("asleep", 26 * 3600),
            ];
            state.sessions = vec![
                serde_json::from_value(serde_json::json!({
                    "chatId": "c1",
                    "deviceId": "server",
                    "status": "working",
                    "startedAt": null,
                    "updatedAt": Utc::now(),
                }))
                .unwrap(),
            ];
            state
        });
        let section = cx.new(|_| DeviceUpdatesSection::new(state.clone()));
        section.update(cx, |s, cx| s.viewed(cx));
        let opened = wire.requests(cx);
        let watched: BTreeSet<(String, String)> = opened
            .iter()
            .map(|r| {
                (
                    r["method"].as_str().unwrap().to_string(),
                    r["params"]["targetDeviceId"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            watched,
            BTreeSet::from([
                (methods::UPDATE_STATUS.into(), "local".into()),
                (methods::UPDATE_STATUS.into(), "server".into()),
                (methods::WATCH_HARNESS_UPDATES.into(), "local".into()),
                (methods::WATCH_HARNESS_UPDATES.into(), "server".into()),
            ]),
            "online computers only"
        );
        let item = |value: serde_json::Value| serde_json::json!({ "item": value });
        wire.reply(
            of(&opened, methods::UPDATE_STATUS, "local"),
            item(serde_json::to_value(app("0.7.0", Some("0.7.1"), false)).unwrap()),
            cx,
        );
        wire.reply(
            of(&opened, methods::UPDATE_STATUS, "server"),
            item(serde_json::to_value(app("0.7.0", Some("0.7.1"), true)).unwrap()),
            cx,
        );
        wire.reply(
            of(&opened, methods::WATCH_HARNESS_UPDATES, "local"),
            item(serde_json::json!([agent(
                HarnessId::ClaudeCode,
                Phase::Available,
                true
            )])),
            cx,
        );
        wire.reply(
            of(&opened, methods::WATCH_HARNESS_UPDATES, "server"),
            item(serde_json::json!([agent(
                HarnessId::Codex,
                Phase::Available,
                true
            )])),
            cx,
        );
        section.read_with(cx, |s, cx| {
            let rows = s.rows(cx);
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[0].app_action(), AppAction::FromSidebar);
            assert!(rows[1].busy && rows[1].app_action() == AppAction::Apply);
            assert!(!rows[2].online);
        });

        // A session runs on the server: the app update there asks first.
        section.update(cx, |s, cx| s.update_all(false, cx));
        assert!(wire.requests(cx).is_empty(), "nothing before the answer");
        section.read_with(cx, |s, _| {
            assert_eq!(s.confirm.as_deref(), Some(&["server".to_string()][..]))
        });

        // "Skip those": agents everywhere, no app restart on the server.
        section.update(cx, |s, cx| s.skip_busy(cx));
        let calls = wire.requests(cx);
        let mut sent: Vec<(String, String)> = calls
            .iter()
            .map(|r| {
                (
                    r["method"].as_str().unwrap().to_string(),
                    r["params"]["targetDeviceId"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        sent.sort();
        assert_eq!(
            sent,
            [
                (
                    methods::APPLY_HARNESS_UPDATE.to_string(),
                    "local".to_string()
                ),
                (
                    methods::APPLY_HARNESS_UPDATE.to_string(),
                    "server".to_string()
                ),
            ]
        );
        section.read_with(cx, |s, _| {
            assert_eq!(s.outcomes["asleep"], Outcome::Offline);
            assert_eq!(s.outcomes["server"], Outcome::Updating);
        });
        wire.reply(
            of(&calls, methods::APPLY_HARNESS_UPDATE, "local"),
            serde_json::json!({ "ok": {} }),
            cx,
        );
        wire.reply(
            of(&calls, methods::APPLY_HARNESS_UPDATE, "server"),
            serde_json::json!({ "err": "update cancelled by the provider" }),
            cx,
        );
        section.read_with(cx, |s, _| {
            assert_eq!(
                s.outcomes["local"],
                Outcome::Done {
                    agents: 1,
                    waiting: 0,
                    app: None,
                    held: false
                }
            );
            assert!(
                matches!(&s.outcomes["server"], Outcome::Failed(m) if m.starts_with("Couldn’t update Codex on server")),
                "{:?}",
                s.outcomes["server"]
            );
        });

        // "Update anyway": the server's app is applied, after its agents.
        section.update(cx, |s, cx| {
            s.confirm = Some(vec!["server".into()]);
            s.update_anyway(cx)
        });
        let calls = wire.requests(cx);
        let agent_call = of(&calls, methods::APPLY_HARNESS_UPDATE, "server");
        assert!(
            calls.iter().all(|r| r["method"] != methods::APPLY_UPDATE),
            "the app waits for the agents"
        );
        wire.reply(agent_call, serde_json::json!({ "ok": {} }), cx);
        let calls = wire.requests(cx);
        let app_call = of(&calls, methods::APPLY_UPDATE, "server");
        wire.reply(
            app_call,
            serde_json::json!({ "ok": { "ok": true, "version": "0.7.1" } }),
            cx,
        );
        section.read_with(cx, |s, _| {
            assert_eq!(
                s.outcomes["server"],
                Outcome::Done {
                    agents: 1,
                    waiting: 0,
                    app: Some("0.7.1".into()),
                    held: false
                }
            );
        });
        assert!(
            wire.requests(cx)
                .iter()
                .all(|r| r["method"] != methods::APPLY_UPDATE
                    || r["params"]["targetDeviceId"] == "server"),
            "never the desktop app here"
        );

        // A turn runs on the server's Codex: its update waits for that run
        // and doesn't answer (ApplyHarnessUpdate holds its reply until the
        // turn ends). The app update doesn't wait behind it.
        section.update(cx, |s, cx| {
            s.confirm = Some(vec!["server".into()]);
            s.update_anyway(cx)
        });
        let calls = wire.requests(cx);
        of(&calls, methods::APPLY_HARNESS_UPDATE, "server");
        assert!(calls.iter().all(|r| r["method"] != methods::APPLY_UPDATE));
        wire.reply(
            of(&opened, methods::WATCH_HARNESS_UPDATES, "server"),
            item(serde_json::json!([agent(
                HarnessId::Codex,
                Phase::WaitingForIdle,
                true
            )])),
            cx,
        );
        cx.executor().advance_clock(AGENT_POLL);
        let calls = wire.requests(cx);
        let app_call = of(&calls, methods::APPLY_UPDATE, "server");
        wire.reply(
            app_call,
            serde_json::json!({ "ok": { "ok": true, "version": "0.7.1" } }),
            cx,
        );
        section.read_with(cx, |s, _| {
            assert_eq!(
                s.outcomes["server"],
                Outcome::Done {
                    agents: 0,
                    waiting: 1,
                    app: Some("0.7.1".into()),
                    held: false
                }
            );
        });

        // The server is back on 0.7.1 and the Mac that slept is online: the
        // reports about them stop being true and go.
        wire.reply(
            of(&opened, methods::UPDATE_STATUS, "server"),
            item(serde_json::to_value(app("0.7.1", Some("0.7.1"), true)).unwrap()),
            cx,
        );
        state.update(cx, |state, _| {
            state.devices = vec![device("local", 0), device("server", 5), device("asleep", 1)]
        });
        section.update(cx, |s, cx| s.viewed(cx));
        wire.requests(cx);
        section.read_with(cx, |s, _| {
            assert!(!s.outcomes.contains_key("server"), "{:?}", s.outcomes);
            assert!(!s.outcomes.contains_key("asleep"), "{:?}", s.outcomes);
        });

        // The local engine reconnects: the streams open again on the new
        // connection instead of staying on the closed one.
        let (out2, mut requests2) = tokio::sync::mpsc::channel(64);
        let (_replies2, inbound2) = tokio::sync::mpsc::channel(64);
        let engine2 = crate::state::EngineHandle::from_test_client(halterio_rpc::RpcClient::new(
            out2, inbound2,
        ));
        state.update(cx, |state, _| state.set_test_engine(engine2));
        section.update(cx, |s, cx| s.viewed(cx));
        cx.run_until_parked();
        let mut reopened = BTreeSet::new();
        while let Ok(text) = requests2.try_recv() {
            let request: serde_json::Value = serde_json::from_str(&text).unwrap();
            reopened.insert((
                request["method"].as_str().unwrap().to_string(),
                request["params"]["targetDeviceId"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            ));
        }
        assert!(
            reopened.contains(&(methods::UPDATE_STATUS.to_string(), "server".to_string())),
            "{reopened:?}"
        );

        // The page stops rendering: the streams go.
        cx.executor().advance_clock(VIEWED_WITHIN * 3);
        section.read_with(cx, |s, _| {
            assert!(s.watched.is_empty() && s.reaper.is_none())
        });
    }
}
