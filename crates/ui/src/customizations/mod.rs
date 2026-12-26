//! Customizations in the window (docs/customizations.md): the app's half.
//!
//! The engine lists what's in `~/.halterio/customizations` and decides what
//! may run ([`halterio_engine::customizations`]). This host follows that
//! list, runs each customization's window code (`init.luau`) in its own
//! sandboxed VM ([`halterio_customize::window`]), and draws what it placed
//! into the slots Halterio offers. Each slot is one marked line in the
//! inherited UI that calls a function here:
//!
//! - [`composer_chips`]: `#chat-composer`, a row of chips above the input
//!   (`composer.rs`);
//! - [`header_items`]: `#session-header`, after the title (`shell/tabs.rs`);
//! - [`row_badges`]: `.session-row`, each sidebar row's corner (`shell.rs`);
//! - [`panel_view`]: `#panel`, a tab of its own in the right panel;
//! - [`pages`] and [`page_view`]: `#page`, an item of its own in the
//!   sidebar's navigation and the page it opens (`shell/sidebar_nav.rs`,
//!   `shell/customization_pane.rs`).
//!
//! Where a slot offers it, a customization draws in place of Halterio's
//! own: [`row_replacement`], [`header_replacement`], [`canvas_replacement`].
//! Each returns `None` unless a replacement drew, and the hook then draws
//! Halterio's own, so the built-in is always the fallback. [`hidden`] says
//! whether a customization hides one of the parts Halterio lets go.
//!
//! **Updates.** A customization depends only on the customization API
//! ([`halterio_customize::api`]), which Halterio keeps across its updates.
//! As a second line, every load builds each placement once with a sample
//! `ctx` before any of it draws ([`WindowRuntime::self_check`]). The host
//! remembers which Halterio each customization last passed under
//! ([`checked`]): one that passed before and fails the same code under a
//! new Halterio is turned off at once, and the person is offered an agent
//! to fix it. `HALTERIO_CUSTOMIZATIONS=off` starts Halterio with none.
//!
//! A view is a [`VisualFrame`] (the renderer of agents' visuals) over the
//! customization's shared VM, so it looks native in every theme. Nothing a
//! customization does can break the window: a failing build draws nothing
//! there, and after [`MAX_FAILURES`] the host turns it off and says why
//! (the engine turns it back on when its files change).

pub mod approval;
pub mod checked;
pub mod glyphs;
mod snapshot;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    ParentElement as _,
    SharedString, Styled as _, Subscription, Task, div, px,
};
use halterio_customize::window::{Options, Placement, Side, WindowRuntime};
use halterio_customize::{Element, Slot};
use halterio_rpc::methods;
use serde_json::{Value as Json, json};

use crate::state::AppState;
use crate::theme::Theme;
use crate::visuals::VisualFrame;

/// Failed builds, handlers or callbacks before the host turns one off.
pub const MAX_FAILURES: u32 = 3;
/// Build time flagged as slow: per node, and for all of one customization's
/// views in one pass.
pub const SLOW_PER_NODE: Duration = Duration::from_millis(1);
pub const SLOW_PER_FRAME: Duration = Duration::from_millis(8);
/// Views not drawn for this long are dropped.
const VIEW_TTL: Duration = Duration::from_secs(30);
/// Height of the composer's chip row (a badge's).
pub const CHIP_HEIGHT: f32 = crate::badges::BADGE_HEIGHT;

/// One customization as the engine lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub status: String,
    pub hash: String,
    /// The customization API its manifest names.
    pub api: u32,
    /// Its folder on this computer.
    pub dir: Option<std::path::PathBuf>,
    pub raw: Json,
}

impl Item {
    fn from_json(raw: &Json) -> Option<Self> {
        Some(Self {
            id: raw["id"].as_str()?.to_owned(),
            name: raw["name"].as_str().unwrap_or(raw["id"].as_str()?).to_owned(),
            status: raw["status"].as_str().unwrap_or("broken").to_owned(),
            hash: raw["hash"].as_str().unwrap_or_default().to_owned(),
            api: raw["api"]
                .as_u64()
                .map_or(halterio_customize::api::API_VERSION, |api| api as u32),
            dir: raw["dir"].as_str().map(std::path::PathBuf::from),
            raw: raw.clone(),
        })
    }
}

/// What the window made of one customization, for Settings and the
/// engine's `CustomizationStatus`.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub hash: String,
    pub error: Option<String>,
    pub failures: u32,
    pub slow: Option<String>,
    pub placements: Vec<Placement>,
    /// The parts of Halterio's own window it hides.
    pub hidden: Vec<Element>,
    pub logs: Vec<String>,
}

struct Loaded {
    runtime: Option<Rc<WindowRuntime>>,
    info: Runtime,
    _timers: Vec<Task<()>>,
    /// Build time of its views in the current pass.
    pass: Duration,
    turned_off: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ViewKey {
    id: String,
    ix: usize,
    ctx: u64,
}

struct View {
    frame: Entity<VisualFrame>,
    seen: Instant,
    error: Option<SharedString>,
    _observe: Subscription,
}

/// Answers service calls when no engine runs (fixtures).
pub type ServiceStub = Rc<dyn Fn(&str, &str, &Json) -> Result<Json, String>>;

pub struct Host {
    state: Entity<AppState>,
    stub: Option<ServiceStub>,
    items: Vec<Item>,
    loaded: HashMap<String, Loaded>,
    views: HashMap<ViewKey, View>,
    watching: bool,
    reports: HashSet<String>,
    report_task: Option<Task<()>>,
    /// Which Halterio each customization last passed its check under, and
    /// those an update broke (what the person is told, and the prompt an
    /// agent gets to fix it).
    checked: checked::Records,
    /// Every part some loaded customization hides.
    hidden: HashSet<Element>,
    _tasks: Vec<Task<()>>,
    _observe: Option<Subscription>,
}

struct HostGlobal(Entity<Host>);
impl Global for HostGlobal {}

/// Start following the engine's customizations (once, from the shell).
pub fn init(state: Entity<AppState>, cx: &mut App) -> Entity<Host> {
    if let Some(host) = cx.try_global::<HostGlobal>() {
        return host.0.clone();
    }
    let host = cx.new(|cx| {
        let observe = cx.observe(&state, |host: &mut Host, _, cx| host.start(cx));
        let mut host = Host::detached(state.clone());
        host.checked = checked::Records::open(crate::settings::data_dir(cx));
        host._observe = Some(observe);
        host.start(cx);
        host
    });
    cx.set_global(HostGlobal(host.clone()));
    host
}

/// The host, if [`init`] ran.
pub fn host(cx: &App) -> Option<Entity<Host>> {
    cx.try_global::<HostGlobal>().map(|g| g.0.clone())
}

impl Host {
    /// A host with no engine (fixtures, tests): feed it [`Host::set_items`]
    /// and [`Host::load_source`].
    pub fn detached(state: Entity<AppState>) -> Self {
        Self {
            state,
            stub: None,
            items: Vec::new(),
            loaded: HashMap::new(),
            views: HashMap::new(),
            watching: false,
            reports: HashSet::new(),
            report_task: None,
            checked: checked::Records::default(),
            hidden: HashSet::new(),
            _tasks: Vec::new(),
            _observe: None,
        }
    }

    /// Start from `records` of what passed under which Halterio (tests).
    pub fn with_checked(mut self, records: checked::Records) -> Self {
        self.checked = records;
        self
    }

    /// The customization an update broke, if `id` is one.
    pub fn broke_on_update(&self, id: &str) -> Option<&checked::Broke> {
        self.checked.broke(id)
    }

    /// Answer service calls with `stub` (fixtures: no engine runs).
    pub fn with_service_stub(mut self, stub: ServiceStub) -> Self {
        self.stub = Some(stub);
        self
    }

    /// Install `host` as the window's host (fixtures).
    pub fn install(host: Entity<Host>, cx: &mut App) {
        cx.set_global(HostGlobal(host));
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn runtime(&self, id: &str) -> Option<&Runtime> {
        self.loaded.get(id).map(|l| &l.info)
    }

    /// Follow the engine's list once it's there.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.watching || paused() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        // An engine without customizations (an older daemon, a test double)
        // is never asked.
        if !engine
            .engine_info()
            .supports(halterio_proto::capabilities::CUSTOMIZATIONS_V1)
        {
            return;
        }
        self.watching = true;
        let list_engine = engine.clone();
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                if let Ok(mut stream) = list_engine
                    .client()
                    .subscribe_checked(methods::WATCH_CUSTOMIZATIONS, json!({}))
                    .await
                {
                    while let Some(list) = stream.recv().await {
                        if this.update(cx, |host, cx| host.apply_list(&list, cx)).is_err() {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
        // Pictures of the window for an agent's `customization_status`.
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                if let Ok(mut stream) = engine
                    .client()
                    .subscribe_checked(methods::WATCH_CUSTOMIZATION_REQUESTS, json!({}))
                    .await
                {
                    while let Some(request) = stream.recv().await {
                        if this.update(cx, |host, cx| host.prepare_request(&request, cx)).is_err() {
                            return;
                        }
                        // A frame or two to lay the windows out again.
                        cx.background_executor().timer(Duration::from_millis(200)).await;
                        let answer = this
                            .update(cx, |host, cx| host.answer_request(&request, cx))
                            .unwrap_or_else(|_| json!({ "error": "The window closed" }));
                        let mut params = answer;
                        params["requestId"] = request["requestId"].clone();
                        let _ = engine
                            .client()
                            .call(methods::ANSWER_CUSTOMIZATION_REQUEST, params)
                            .await;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }

    /// Before a snapshot: forget where views were, and draw every window
    /// again, so the picture shows only what this customization draws now.
    fn prepare_request(&mut self, request: &Json, cx: &mut Context<Self>) {
        if request["kind"] == "snapshot" {
            snapshot::forget_drawn();
            cx.refresh_windows();
        }
    }

    fn answer_request(&mut self, request: &Json, cx: &mut Context<Self>) -> Json {
        if request["kind"] != "snapshot" {
            return json!({ "error": "Unknown request" });
        }
        let id = request["id"].as_str().unwrap_or("customization");
        let Some(data_dir) = crate::settings::data_dir(cx) else {
            return json!({ "error": "No data folder to save the picture in" });
        };
        match snapshot::capture(&data_dir, id, cx) {
            Ok(path) => json!({ "path": path.display().to_string() }),
            Err(error) => json!({ "error": error }),
        }
    }

    /// The engine's list changed: load what's newly on, drop what isn't.
    pub fn apply_list(&mut self, list: &Json, cx: &mut Context<Self>) {
        let items: Vec<Item> = list["customizations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Item::from_json)
            .collect();
        self.set_items(items, cx);
    }

    pub fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        let on: HashMap<String, String> = items
            .iter()
            .filter(|i| i.status == "on")
            .map(|i| (i.id.clone(), i.hash.clone()))
            .collect();
        // A customization that newly waits for the person: say so, once.
        if !self.items.is_empty() || self.watching {
            for item in items.iter().filter(|i| i.status == "waiting") {
                let was_waiting = self
                    .items
                    .iter()
                    .any(|old| old.id == item.id && old.status == "waiting" && old.raw["digest"] == item.raw["digest"]);
                if !was_waiting && self.watching {
                    let (state, review) = (self.state.clone(), item.clone());
                    crate::toast::show_with_action(
                        cx,
                        crate::toast::ToastKind::Info,
                        format!("“{}” asks for more than drawing: it waits for you", item.name),
                        "Review",
                        move |_, cx| approval::open(state.clone(), review.clone(), cx),
                    );
                }
            }
        }
        let before = self.loaded.len();
        self.loaded
            .retain(|id, loaded| on.get(id) == Some(&loaded.info.hash));
        let changed = before != self.loaded.len();
        self.views.retain(|key, _| on.contains_key(&key.id));
        // An edit is a new try: what an update broke is no longer the code
        // there is. So is a customization that's gone.
        self.checked.keep_broke(
            &items
                .iter()
                .map(|item| (item.id.as_str(), item.hash.as_str()))
                .collect(),
        );
        self.items = items;
        if changed {
            self.rehide();
        }
        let engine = self.state.read(cx).engine().cloned();
        for (id, hash) in on {
            if self.loaded.contains_key(&id) {
                continue;
            }
            // Placeholder while its source is read, so it isn't read twice.
            self.loaded.insert(
                id.clone(),
                Loaded {
                    runtime: None,
                    info: Runtime {
                        hash: hash.clone(),
                        ..Default::default()
                    },
                    _timers: Vec::new(),
                    pass: Duration::ZERO,
                    turned_off: false,
                },
            );
            let Some(engine) = engine.clone() else { continue };
            let item = self.items.iter().find(|item| item.id == id);
            let api = item.map_or(halterio_customize::api::API_VERSION, |item| item.api);
            let dir = item.and_then(|item| item.dir.clone());
            // It's on, so what it asks for was allowed.
            let may_replace = item
                .and_then(|item| item.raw["capabilities"].as_array())
                .is_some_and(|granted| granted.iter().any(|name| name == "window"));
            cx.spawn(async move |this, cx| {
                let read = engine
                    .client()
                    .call(methods::READ_CUSTOMIZATION, json!({ "id": id }))
                    .await;
                // Its pictures (`ui.image`), read off the main thread.
                let assets = match dir {
                    Some(dir) => {
                        cx.background_executor()
                            .spawn(async move { halterio_customize::pictures::load(&dir) })
                            .await
                    }
                    None => Default::default(),
                };
                let _ = this.update(cx, |host, cx| match read {
                    Ok(read) if read["hash"] == hash.as_str() => host.load_source_with(
                        &id,
                        &hash,
                        read["source"].as_str().unwrap_or_default(),
                        Options { api, assets, may_replace },
                        cx,
                    ),
                    Ok(_) => {}
                    Err(error) => host.fail_load(&id, error.to_string(), cx),
                });
            })
            .detach();
        }
        if changed {
            cx.notify();
            cx.refresh_windows();
        }
    }

    fn fail_load(&mut self, id: &str, error: String, cx: &mut Context<Self>) {
        if let Some(loaded) = self.loaded.get_mut(id) {
            loaded.info.error = Some(error);
            loaded.runtime = None;
        }
        self.rehide();
        self.report(id, cx);
        cx.notify();
    }

    /// Run `source` as `id`'s window code (also how fixtures load one).
    pub fn load_source(&mut self, id: &str, hash: &str, source: &str, cx: &mut Context<Self>) {
        self.load_source_with(id, hash, source, Options::default(), cx);
    }

    /// [`load_source`](Self::load_source), under the API and with the
    /// pictures `options` names.
    pub fn load_source_with(
        &mut self,
        id: &str,
        hash: &str,
        source: &str,
        options: Options,
        cx: &mut Context<Self>,
    ) {
        self.views.retain(|key, _| key.id != id);
        let mut info = Runtime {
            hash: hash.to_owned(),
            ..Default::default()
        };
        let mut timers = Vec::new();
        // Loaded, then every placement built once with a sample `ctx`,
        // before any of it draws in the window.
        let loaded = WindowRuntime::load_with(id, source, options)
            .and_then(|runtime| runtime.self_check().map(|()| runtime));
        let outcome = loaded.as_ref().map(|_| ()).map_err(Clone::clone);
        let verdict = self.checked.verdict(id, hash, &outcome);
        let runtime = match loaded {
            Ok(runtime) => {
                let runtime = Rc::new(runtime);
                info.placements = runtime.placements();
                info.hidden = runtime.hidden();
                info.logs = runtime.logs();
                for (ix, every) in runtime.timers().into_iter().enumerate() {
                    let id = id.to_owned();
                    timers.push(cx.spawn(async move |this, cx| loop {
                        cx.background_executor().timer(every).await;
                        if this.update(cx, |host, cx| host.fire(&id, ix, cx)).is_err() {
                            return;
                        }
                    }));
                }
                Some(runtime)
            }
            Err(error) => {
                tracing::info!(customization = id, %error, "customization didn't load");
                info.error = Some(error);
                None
            }
        };
        self.loaded.insert(
            id.to_owned(),
            Loaded {
                runtime,
                info,
                _timers: timers,
                pass: Duration::ZERO,
                turned_off: false,
            },
        );
        self.rehide();
        self.after_script(id, cx);
        match verdict {
            checked::Verdict::Works => self.checked.passed(id, hash),
            checked::Verdict::Broken => {}
            checked::Verdict::BrokeOnUpdate { worked_with } => {
                let error = outcome.err().unwrap_or_default();
                self.broke_on_update_now(id, hash, &worked_with, &error, cx);
            }
        }
        self.report(id, cx);
        cx.notify();
        cx.refresh_windows();
    }

    /// `id` ran under `worked_with` and the same code fails under this
    /// Halterio: turn it off now (its files turn it back on), say so, and
    /// offer an agent to fix it.
    fn broke_on_update_now(
        &mut self,
        id: &str,
        hash: &str,
        worked_with: &str,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        let item = self.items.iter().find(|item| item.id == id);
        let name = item.map_or_else(|| id.to_owned(), |item| item.name.clone());
        let dir = item.and_then(|item| item.dir.clone());
        let broke = checked::Broke::new(id, &name, dir.as_deref(), hash, worked_with, error);
        tracing::warn!(customization = id, worked_with, %error, "customization broke on update");
        if let Some(loaded) = self.loaded.get_mut(id) {
            loaded.runtime = None;
            loaded.turned_off = true;
            loaded.info.error = Some(broke.reason.clone());
        }
        if let Some(engine) = self.state.read(cx).engine().cloned() {
            let (id, reason) = (id.to_owned(), broke.reason.clone());
            cx.spawn(async move |_, _| {
                let _ = engine
                    .client()
                    .call(
                        methods::SET_CUSTOMIZATION_OFF,
                        json!({ "id": id, "off": true, "failed": true, "reason": reason }),
                    )
                    .await;
            })
            .detach();
        }
        if self.watching {
            let prompt = broke.prompt.clone();
            crate::toast::show_with_action(
                cx,
                crate::toast::ToastKind::Error,
                format!("“{name}” stopped working with this update, so it’s off"),
                "Fix with an agent",
                move |window, cx| fix_with_an_agent(&prompt, window, cx),
            );
        }
        self.checked.set_broke(id, broke);
    }

    /// Every part some loaded customization hides, again.
    fn rehide(&mut self) {
        self.hidden = self
            .loaded
            .values()
            .filter(|loaded| loaded.runtime.is_some())
            .flat_map(|loaded| loaded.info.hidden.iter().copied())
            .collect();
    }

    fn fire(&mut self, id: &str, ix: usize, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime_of(id) else { return };
        if let Err(error) = runtime.fire(ix) {
            self.failed(id, error, cx);
        }
        self.after_script(id, cx);
    }

    fn runtime_of(&self, id: &str) -> Option<Rc<WindowRuntime>> {
        self.loaded.get(id)?.runtime.clone()
    }

    /// After any of `id`'s code ran: send its service calls, and build its
    /// views again if it asked.
    fn after_script(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime_of(id) else { return };
        let calls = runtime.take_calls();
        if !calls.is_empty() {
            let engine = self.state.read(cx).engine().cloned();
            if engine.is_none()
                && let Some(stub) = self.stub.clone()
            {
                for call in calls {
                    if let Err(error) = runtime.answer(call.id, stub(id, &call.method, &call.args)) {
                        self.failed(id, error, cx);
                    }
                }
                if runtime.take_refresh() {
                    self.refresh(id, cx);
                }
                return;
            }
            for call in calls {
                let id = id.to_owned();
                let engine = engine.clone();
                cx.spawn(async move |this, cx| {
                    let answer = match engine {
                        None => Err("offline: Halterio's engine isn't running".to_owned()),
                        Some(engine) => match engine
                            .client()
                            .call(
                                methods::CALL_CUSTOMIZATION_SERVICE,
                                json!({ "id": id, "method": call.method, "args": call.args }),
                            )
                            .await
                        {
                            Ok(reply) if reply["ok"] == true => Ok(reply["value"].clone()),
                            Ok(reply) => Err(format!(
                                "{}: {}",
                                reply["reason"].as_str().unwrap_or("failed"),
                                reply["message"].as_str().unwrap_or_default()
                            )),
                            Err(error) => Err(format!("offline: {error}")),
                        },
                    };
                    let _ = this.update(cx, |host, cx| {
                        let Some(runtime) = host.runtime_of(&id) else { return };
                        if let Err(error) = runtime.answer(call.id, answer) {
                            host.failed(&id, error, cx);
                        }
                        host.after_script(&id, cx);
                    });
                })
                .detach();
            }
        }
        if runtime.take_refresh() {
            self.refresh(id, cx);
        }
    }

    /// Build every view of `id` again.
    fn refresh(&mut self, id: &str, cx: &mut Context<Self>) {
        let frames: Vec<Entity<VisualFrame>> = self
            .views
            .iter()
            .filter(|(key, _)| key.id == id)
            .map(|(_, view)| view.frame.clone())
            .collect();
        for frame in frames {
            frame.update(cx, |frame, cx| frame.refresh(cx));
        }
        cx.notify();
        // A view that drew nothing may draw now (or the reverse): the
        // composer sizes its strips around it.
        cx.refresh_windows();
    }

    /// A build, handler or callback of `id` failed.
    fn failed(&mut self, id: &str, error: impl Into<String>, cx: &mut Context<Self>) {
        let error = error.into();
        let Some(loaded) = self.loaded.get_mut(id) else { return };
        loaded.info.failures += 1;
        loaded.info.error = Some(error.clone());
        tracing::info!(customization = id, %error, failures = loaded.info.failures, "customization failed");
        if loaded.info.failures >= MAX_FAILURES && !loaded.turned_off {
            loaded.turned_off = true;
            loaded.runtime = None;
            self.views.retain(|key, _| key.id != id);
            self.rehide();
            let reason = format!(
                "Turned off after it failed {MAX_FAILURES} times: {error}. Editing its files turns it back on."
            );
            if let Some(engine) = self.state.read(cx).engine().cloned() {
                let id = id.to_owned();
                cx.spawn(async move |_, _| {
                    let _ = engine
                        .client()
                        .call(
                            methods::SET_CUSTOMIZATION_OFF,
                            json!({ "id": id, "off": true, "failed": true, "reason": reason }),
                        )
                        .await;
                })
                .detach();
            }
        }
        self.report(id, cx);
        cx.notify();
    }

    /// Send what the window made of `id` to the engine, soon.
    fn report(&mut self, id: &str, cx: &mut Context<Self>) {
        self.reports.insert(id.to_owned());
        if self.report_task.is_some() {
            return;
        }
        self.report_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let Ok((engine, reports)) = this.update(cx, |host, cx| {
                host.report_task = None;
                let ids: Vec<String> = host.reports.drain().collect();
                let reports: Vec<Json> = ids.iter().map(|id| host.report_of(id)).collect();
                (host.state.read(cx).engine().cloned(), reports)
            }) else {
                return;
            };
            let Some(engine) = engine else { return };
            for report in reports {
                let _ = engine
                    .client()
                    .call(methods::REPORT_CUSTOMIZATION_RUNTIME, report)
                    .await;
            }
        }));
    }

    fn report_of(&self, id: &str) -> Json {
        let Some(loaded) = self.loaded.get(id) else {
            return json!({ "id": id, "loaded": false });
        };
        let now = Instant::now();
        let placements: Vec<Json> = loaded
            .info
            .placements
            .iter()
            .enumerate()
            .map(|(ix, p)| {
                let drawn = self
                    .views
                    .iter()
                    .filter(|(k, v)| k.id == id && k.ix == ix && now.duration_since(v.seen) < Duration::from_secs(5))
                    .filter(|(_, v)| v.error.is_none())
                    .count();
                json!({
                    "at": p.slot.selector(),
                    "side": p.side.name(),
                    "title": p.title,
                    "drawn": drawn,
                })
            })
            .collect();
        json!({
            "id": id,
            "hash": loaded.info.hash,
            "loaded": loaded.runtime.is_some(),
            "error": loaded.info.error,
            "failures": loaded.info.failures,
            "slow": loaded.info.slow,
            "placements": placements,
            "hidden": loaded.info.hidden.iter().map(|e| e.selector()).collect::<Vec<_>>(),
            "brokeOnUpdate": self.checked.broke(id).map(|broke| broke.reason.clone()),
            "logs": loaded.runtime.as_ref().map(|r| r.logs()).unwrap_or_default(),
        })
    }

    /// The views placed in `slot` for `ctx`, building any that are new:
    /// those beside Halterio's own, or (`replace`) those in its place.
    fn views_for(
        &mut self,
        slot: Slot,
        replace: bool,
        ctx: &Json,
        cx: &mut Context<Self>,
    ) -> Vec<(String, Entity<VisualFrame>)> {
        let ctx_hash = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            ctx.to_string().hash(&mut hasher);
            hasher.finish()
        };
        let mut ids: Vec<String> = self.loaded.keys().cloned().collect();
        ids.sort();
        let mut out = Vec::new();
        let now = Instant::now();
        for id in ids {
            let Some(runtime) = self.runtime_of(&id) else { continue };
            let sides: Vec<Side> = self.loaded[&id].info.placements.iter().map(|p| p.side).collect();
            for ix in runtime.placements_in(slot) {
                if (sides.get(ix) == Some(&Side::Replace)) != replace {
                    continue;
                }
                let key = ViewKey {
                    id: id.clone(),
                    ix,
                    ctx: ctx_hash,
                };
                if let Some(view) = self.views.get_mut(&key) {
                    view.seen = now;
                    out.push((id.clone(), view.frame.clone()));
                    continue;
                }
                let visual = match runtime.view(ix, ctx) {
                    Ok(visual) => visual,
                    Err(error) => {
                        self.failed(&id, error, cx);
                        continue;
                    }
                };
                let name = self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map_or(id.clone(), |i| i.name.clone());
                let frame_id: SharedString = format!("customization:{id}:{ix}:{ctx_hash:x}").into();
                // A chip sizes to its content; a pane, the canvas and a
                // replaced row take the width they're given.
                let inline = match slot {
                    Slot::Panel | Slot::Page | Slot::NewSession => false,
                    Slot::SessionRow => !replace,
                    Slot::Composer | Slot::SessionHeader => true,
                };
                let frame = cx.new(|cx| VisualFrame::hosted(frame_id, name, visual, inline, cx));
                let first_error = frame.read(cx).error();
                let (took, nodes) = frame.read(cx).last_build();
                self.note_build(&id, took, nodes);
                let observe_id = id.clone();
                let observe_key = key.clone();
                let observe = cx.observe(&frame, move |host: &mut Host, frame, cx| {
                    let error = frame.read(cx).error();
                    let (took, nodes) = frame.read(cx).last_build();
                    host.note_build(&observe_id, took, nodes);
                    let fresh = host
                        .views
                        .get_mut(&observe_key)
                        .map(|view| std::mem::replace(&mut view.error, error.clone()) != error)
                        .unwrap_or(false);
                    if fresh && let Some(error) = error {
                        host.failed(&observe_id, error.to_string(), cx);
                    }
                    // A handler may have called the service or a refresh.
                    host.after_script(&observe_id, cx);
                });
                if let Some(error) = &first_error {
                    self.failed(&id, error.to_string(), cx);
                }
                self.views.insert(
                    key,
                    View {
                        frame: frame.clone(),
                        seen: now,
                        error: first_error,
                        _observe: observe,
                    },
                );
                self.after_script(&id, cx);
                self.report(&id, cx);
                out.push((id.clone(), frame));
            }
        }
        // Views no slot drew for a while go.
        self.views.retain(|_, view| now.duration_since(view.seen) < VIEW_TTL);
        out
    }

    fn note_build(&mut self, id: &str, took: Duration, nodes: usize) {
        let Some(loaded) = self.loaded.get_mut(id) else { return };
        loaded.pass += took;
        let per_node = took / nodes.max(1) as u32;
        let slow = if per_node > SLOW_PER_NODE {
            Some(format!(
                "A view took {:.1} ms for {nodes} nodes (over 1 ms a node)",
                took.as_secs_f64() * 1000.0
            ))
        } else if loaded.pass > SLOW_PER_FRAME {
            Some(format!(
                "Its views took {:.1} ms together (over 8 ms a frame)",
                loaded.pass.as_secs_f64() * 1000.0
            ))
        } else {
            None
        };
        if slow.is_some() {
            loaded.info.slow = slow;
        }
    }

    /// A new frame of the window: reset each customization's pass time.
    fn new_pass(&mut self) {
        for loaded in self.loaded.values_mut() {
            loaded.pass = Duration::ZERO;
        }
    }
}

// ---- the session a slot shows ---------------------------------------------

/// `ctx.session` for chat `id` (see `halterio_customize::slots::SESSION_FIELDS`).
pub fn session_ctx(state: &AppState, id: &str) -> Option<Json> {
    let chat = state.chats.iter().find(|c| c.id == id)?;
    let status = match state.display_status_for(chat, chrono::Utc::now()) {
        halterio_proto::ChatIndicator::Working => "working",
        halterio_proto::ChatIndicator::AwaitingInput => "needs_you",
        halterio_proto::ChatIndicator::Errored => "errored",
        halterio_proto::ChatIndicator::Completed => "done",
        halterio_proto::ChatIndicator::Idle => "idle",
    };
    let project = state.space_for_chat(chat).map(project_name);
    // Seconds since 1970, to the minute: a view is kept while its `ctx` is.
    let updated = chat.last_message_at.unwrap_or(chat.created_at).timestamp();
    let updated = updated - updated.rem_euclid(60);
    Some(json!({
        "id": chat.id,
        "title": chat.title,
        "status": status,
        "harness": chat.config.as_ref().map(|c| serde_json::to_value(c.harness).unwrap_or(Json::Null)),
        "device": state.device_name(&chat.device_id).unwrap_or(&chat.device_id),
        "cwd": chat.cwd,
        "branch": chat.branch,
        "project": project,
        "updated": updated,
    }))
}

fn project_name(space: &halterio_proto::Space) -> String {
    space
        .name
        .clone()
        .unwrap_or_else(|| space.path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned())
}

/// A slot's `ctx`: the session it shows (none on the new-session canvas)
/// and its project, or the canvas's.
fn ctx_for(state: &Entity<AppState>, chat_id: Option<&str>, cx: &App) -> Json {
    let state = state.read(cx);
    let session = chat_id
        .filter(|id| !id.is_empty())
        .and_then(|id| session_ctx(state, id));
    let project = match &session {
        Some(session) => session["project"].clone(),
        None => state
            .selected_space
            .as_deref()
            .and_then(|id| state.spaces.iter().find(|s| s.id == id))
            .map_or(Json::Null, |space| json!(project_name(space))),
    };
    json!({ "session": session, "project": project })
}

fn frames(slot: Slot, ctx: &Json, cx: &mut App) -> Vec<(String, Entity<VisualFrame>)> {
    let Some(host) = host(cx) else {
        return Vec::new();
    };
    host.update(cx, |host, cx| {
        if host.loaded.is_empty() {
            return Vec::new();
        }
        host.views_for(slot, false, ctx, cx)
    })
    .into_iter()
    .filter(|(_, frame)| !frame.read(cx).is_nothing())
    .collect()
}

/// What draws in place of Halterio's own in `slot` for `ctx`: the first
/// customization (by id) whose replacement drew. `None` hands the place
/// back to Halterio: nothing replaces it, the replacement returned nil, or
/// it failed.
fn replacement(slot: Slot, ctx: &Json, cx: &mut App) -> Option<Entity<VisualFrame>> {
    let host = host(cx)?;
    host.update(cx, |host, cx| {
        let replaces = host.loaded.values().any(|loaded| {
            loaded.runtime.is_some()
                && loaded
                    .info
                    .placements
                    .iter()
                    .any(|p| p.slot == slot && p.side == Side::Replace)
        });
        if !replaces {
            return Vec::new();
        }
        host.views_for(slot, true, ctx, cx)
    })
    .into_iter()
    .map(|(_, frame)| frame)
    .find(|frame| {
        let frame = frame.read(cx);
        !frame.is_nothing() && frame.error().is_none()
    })
}

/// Fixtures: run `source` as customization `id` in the window's host, with
/// no engine, and with the pictures in `dir` (its folder).
#[doc(hidden)]
pub fn fixture_load(id: &str, source: &str, dir: Option<&std::path::Path>, cx: &mut App) {
    let Some(host) = host(cx) else { return };
    let assets = dir.map(halterio_customize::pictures::load).unwrap_or_default();
    host.update(cx, |host, cx| {
        let mut items = host.items.clone();
        items.retain(|item| item.id != id);
        items.extend(Item::from_json(&json!({
            "id": id, "name": id, "status": "on", "hash": "fixture",
            "dir": dir.map(|dir| dir.display().to_string()),
        })));
        host.set_items(items, cx);
        let options = Options {
            api: halterio_customize::api::API_VERSION,
            may_replace: true,
            assets,
        };
        host.load_source_with(id, "fixture", source, options, cx);
        if let Some(error) = host.runtime(id).and_then(|runtime| runtime.error.clone()) {
            tracing::warn!(customization = id, %error, "the fixture's customization didn't load");
        }
    });
}

/// Whether a customization hides `element`, one of the parts of its own
/// window Halterio lets go (`halterio.hide`). One marked line at the part's
/// own render site asks.
/// An invisible element over customization `id`'s view that records where
/// it draws: a snapshot for its agent shows that part of the window only.
pub(crate) fn drawn_probe(id: String) -> impl IntoElement {
    snapshot::probe(id)
}

pub fn hidden(element: Element, cx: &App) -> bool {
    host(cx).is_some_and(|host| host.read(cx).hidden.contains(&element))
}

/// Whether Halterio was started with its customizations off
/// (`HALTERIO_CUSTOMIZATIONS=off`): the way in when one gets in the way.
pub fn paused() -> bool {
    std::env::var("HALTERIO_CUSTOMIZATIONS")
        .is_ok_and(|value| matches!(value.trim(), "off" | "0" | "false" | "no"))
}

/// Open a new session with `prompt` in the message box, for the person to
/// send: the agent that fixes a customization an update broke.
pub fn fix_with_an_agent(prompt: &str, window: &mut gpui::Window, cx: &mut App) {
    if let Some(Some(shell)) = window.root::<crate::shell::Shell>() {
        shell.update(cx, |shell, cx| shell.draft_new_session(prompt, cx));
    }
}

// ---- the slots ------------------------------------------------------------

/// `#chat-composer`: the chips above the input for chat `chat_key` ("" on
/// the new-session canvas), or `None` when nothing draws there. The
/// composer sizes its strips by arithmetic: this row is always
/// `STRIP_PAD_TOP + CHIP_HEIGHT` high.
pub fn composer_chips(
    state: &Entity<AppState>,
    chat_key: &str,
    pad_x: f32,
    pad_top: f32,
    cx: &mut App,
) -> Option<gpui::Div> {
    if let Some(host) = host(cx) {
        host.update(cx, |host, _| host.new_pass());
    }
    let ctx = ctx_for(state, Some(chat_key), cx);
    let frames = frames(Slot::Composer, &ctx, cx);
    if frames.is_empty() {
        return None;
    }
    let theme = Theme::of(cx).clone();
    Some(
        div()
            .flex()
            .flex_row()
            .gap(px(6.0))
            .px(px(pad_x))
            .pt(px(pad_top))
            .h(px(pad_top + CHIP_HEIGHT))
            .overflow_hidden()
            .children(frames.into_iter().map(|(_, frame)| {
                div()
                    .h(px(CHIP_HEIGHT))
                    .flex_none()
                    .max_w(px(320.0))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .bg(crate::theme::ink(0.06))
                    .text_color(theme.text_muted)
                    .child(frame)
            })),
    )
}

/// `#session-header`: what goes after the open session's title.
pub fn header_items(state: &Entity<AppState>, cx: &mut App) -> Vec<AnyElement> {
    let chat = state.read(cx).selected_chat.clone();
    let Some(chat) = chat else {
        return Vec::new();
    };
    let ctx = ctx_for(state, Some(&chat), cx);
    frames(Slot::SessionHeader, &ctx, cx)
        .into_iter()
        .map(|(_, frame)| {
            div()
                .h(px(22.0))
                .flex_none()
                .max_w(px(240.0))
                .overflow_hidden()
                .flex()
                .items_center()
                .child(frame)
                .into_any_element()
        })
        .collect()
}

/// `.session-row`: badges for the sidebar row of chat `chat_id`.
pub fn row_badges(
    state: &Entity<AppState>,
    chat_id: &str,
    room: RowRoom,
    cx: &mut App,
) -> Vec<AnyElement> {
    if !places_in(Slot::SessionRow, cx) {
        return Vec::new();
    }
    let ctx = row_ctx(state, chat_id, room, cx);
    frames(Slot::SessionRow, &ctx, cx)
        .into_iter()
        .map(|(_, frame)| {
            div()
                .h(px(14.0))
                .flex_none()
                .max_w(px(64.0))
                .overflow_hidden()
                .flex()
                .items_center()
                .child(frame)
                .into_any_element()
        })
        .collect()
}

/// What Halterio tells a row's replacement about the row it draws in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowRoom {
    pub selected: bool,
    pub compact: bool,
    /// The height the row's lines get, in pixels.
    pub height: f32,
}

/// `.session-row`'s `ctx`: the session, its project, and the row's room.
/// Whether any loaded customization places a view in `slot`. The sidebar asks
/// before building a row's `ctx`: that JSON, per row and per render, was a
/// quarter of a row's cost with nothing installed.
fn places_in(slot: Slot, cx: &App) -> bool {
    host(cx).is_some_and(|host| {
        host.read(cx)
            .loaded
            .values()
            .any(|loaded| loaded.info.placements.iter().any(|p| p.slot == slot))
    })
}

fn row_ctx(state: &Entity<AppState>, chat_id: &str, room: RowRoom, cx: &App) -> Json {
    let mut ctx = ctx_for(state, Some(chat_id), cx);
    ctx["row"] = json!({
        "selected": room.selected,
        "compact": room.compact,
        "height": room.height.round() as i64,
    });
    ctx
}

/// `.session-row`, replaced: what a customization draws in place of the
/// lines of chat `chat_id`'s sidebar row, in the room the row gives them.
/// `None`: Halterio draws its own.
pub fn row_replacement(
    state: &Entity<AppState>,
    chat_id: &str,
    room: RowRoom,
    cx: &mut App,
) -> Option<AnyElement> {
    if !places_in(Slot::SessionRow, cx) {
        return None;
    }
    let ctx = row_ctx(state, chat_id, room, cx);
    let frame = replacement(Slot::SessionRow, &ctx, cx)?;
    Some(
        div()
            .w_full()
            .h(px(room.height))
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_center()
            .child(frame)
            .into_any_element(),
    )
}

/// `#session-header`, replaced: what a customization draws in place of
/// the agent's glyph and the open session's title. `None`: Halterio's own.
pub fn header_replacement(state: &Entity<AppState>, cx: &mut App) -> Option<AnyElement> {
    let chat = state.read(cx).selected_chat.clone()?;
    let ctx = ctx_for(state, Some(&chat), cx);
    let frame = replacement(Slot::SessionHeader, &ctx, cx)?;
    Some(
        div()
            .h(px(22.0))
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .child(frame)
            .into_any_element(),
    )
}

/// `#new-session`, replaced: the block a customization draws in place of
/// Halterio's mark and headline, at most this high.
pub const CANVAS_HERO_HEIGHT: f32 = 120.0;

/// `#new-session`, replaced: what a customization draws above the message
/// box in place of the mark and the headline, in a box [`CANVAS_HERO_HEIGHT`]
/// high. `None`: Halterio's own.
pub fn canvas_replacement(state: &Entity<AppState>, cx: &mut App) -> Option<AnyElement> {
    let ctx = ctx_for(state, None, cx);
    let frame = replacement(Slot::NewSession, &ctx, cx)?;
    let theme = Theme::of(cx).clone();
    Some(
        div()
            .debug_selector(|| "customization-new-session-hero".to_owned())
            .w(px(CANVAS_WIDTH))
            .max_w_full()
            .h(px(CANVAS_HERO_HEIGHT))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .text_color(theme.text)
            .child(frame)
            .into_any_element(),
    )
}

/// `#new-session`'s box: at most this wide and high.
pub const CANVAS_WIDTH: f32 = 560.0;
pub const CANVAS_HEIGHT: f32 = 200.0;

/// `#new-session`: what customizations draw on the new-session canvas,
/// stacked in a box of [`CANVAS_HEIGHT`] (the canvas centres its group by
/// arithmetic), or `None` when nothing draws there.
pub fn canvas_views(state: &Entity<AppState>, cx: &mut App) -> Option<AnyElement> {
    let ctx = ctx_for(state, None, cx);
    let frames = frames(Slot::NewSession, &ctx, cx);
    if frames.is_empty() {
        return None;
    }
    let theme = Theme::of(cx).clone();
    Some(
        div()
            .debug_selector(|| "customization-new-session".to_owned())
            .w(px(CANVAS_WIDTH))
            .max_w_full()
            .h(px(CANVAS_HEIGHT))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .text_color(theme.text)
            .children(frames.into_iter().map(|(_, frame)| frame))
            .into_any_element(),
    )
}

/// Panels customizations offer: `(id, title)`.
pub fn panels(cx: &App) -> Vec<(String, String)> {
    let Some(host) = host(cx) else {
        return Vec::new();
    };
    let host = host.read(cx);
    let mut panels: Vec<(String, String)> = host
        .loaded
        .iter()
        .filter(|(_, l)| l.runtime.is_some())
        .flat_map(|(id, l)| {
            l.info
                .placements
                .iter()
                .filter(|p| p.slot == Slot::Panel)
                .map(|p| (id.clone(), p.title.clone().unwrap_or_else(|| id.clone())))
                .collect::<Vec<_>>()
        })
        .collect();
    panels.sort();
    panels
}

/// `#panel`: customization `id`'s panel, for the open session.
pub fn panel_view(state: &Entity<AppState>, id: &str, cx: &mut App) -> AnyElement {
    let chat = state.read(cx).selected_chat.clone();
    let ctx = ctx_for(state, chat.as_deref(), cx);
    let frame = frames(Slot::Panel, &ctx, cx)
        .into_iter()
        .find(|(owner, _)| owner == id)
        .map(|(_, frame)| frame);
    let theme = Theme::of(cx).clone();
    div()
        .size_full()
        .p(px(16.0))
        .text_color(theme.text)
        .when_some(frame, |el, frame| el.child(frame))
        .into_any_element()
}

/// A page a customization adds to the sidebar's navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The customization's id.
    pub id: String,
    pub title: String,
    /// The glyph of its sidebar item, as an asset path.
    pub glyph: &'static str,
    /// What the route and the history carry for it.
    pub handle: u64,
}

/// `#page`: the pages customizations offer, by id.
pub fn pages(cx: &App) -> Vec<Page> {
    let Some(host) = host(cx) else {
        return Vec::new();
    };
    let host = host.read(cx);
    let mut pages: Vec<Page> = host
        .loaded
        .iter()
        .filter(|(_, l)| l.runtime.is_some())
        .flat_map(|(id, l)| {
            l.info.placements.iter().filter(|p| p.slot == Slot::Page).map(move |p| Page {
                id: id.clone(),
                title: p.title.clone().unwrap_or_else(|| id.clone()),
                glyph: p
                    .icon
                    .as_deref()
                    .and_then(glyphs::path)
                    .unwrap_or(crate::icons::LIST),
                handle: page_handle(id),
            })
        })
        .collect();
    pages.sort_by(|a, b| a.id.cmp(&b.id));
    pages
}

/// The route's handle for customization `id`'s page.
pub fn page_handle(id: &str) -> u64 {
    halterio_visual::seed_for(&format!("customization-page:{id}"))
}

/// The page a handle names, while it's offered.
pub fn page_of(handle: u64, cx: &App) -> Option<Page> {
    pages(cx).into_iter().find(|page| page.handle == handle)
}

/// `#page`: customization `id`'s page body, under the sidebar's project
/// filter (`project`, a name, or none under "All projects").
pub fn page_view(id: &str, project: Option<String>, cx: &mut App) -> Option<AnyElement> {
    let ctx = json!({ "session": null, "project": project });
    let frame = frames(Slot::Page, &ctx, cx)
        .into_iter()
        .find(|(owner, _)| owner == id)
        .map(|(_, frame)| frame)?;
    Some(frame.into_any_element())
}

/// The right pane's handle for customization `id`'s panel.
pub fn panel_handle(id: &str) -> u64 {
    halterio_visual::seed_for(&format!("customization-panel:{id}"))
}

/// `(id, title)` of the panel a handle names, while it's offered.
pub fn panel_of(handle: u64, cx: &App) -> Option<(String, String)> {
    panels(cx)
        .into_iter()
        .find(|(id, _)| panel_handle(id) == handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, title: &str) -> halterio_proto::Chat {
        serde_json::from_value(json!({
            "id": id, "deviceId": "dev", "title": title, "archived": false, "cwd": "/work/app",
            "branch": "main", "checkoutId": null, "config": null, "lastMessagePreview": null,
            "lastMessageAt": "2026-11-17T10:00:42Z", "createdAt": "2026-11-17T09:00:00Z",
        }))
        .unwrap()
    }

    fn item(id: &str, hash: &str) -> Item {
        Item::from_json(&json!({ "id": id, "name": id, "status": "on", "hash": hash, "api": 1 })).unwrap()
    }

    /// A host with no engine, over `chats`, installed as the window's.
    fn host(chats: &[(&str, &str)], records: checked::Records, cx: &mut App) -> (Entity<AppState>, Entity<Host>) {
        let chats: Vec<_> = chats.iter().map(|(id, title)| chat(id, title)).collect();
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.chats = chats;
            state
        });
        let host = cx.new(|_| Host::detached(state.clone()).with_checked(records));
        Host::install(host.clone(), cx);
        (state, host)
    }

    const ROOM: RowRoom = RowRoom {
        selected: false,
        compact: false,
        height: 37.0,
    };

    // The hooks' own functions build elements, which only a window's frame
    // may do: the tests ask what they ask, a step earlier.

    /// Whether a customization draws in place of chat `id`'s row lines.
    fn replaces_row(state: &Entity<AppState>, id: &str, cx: &mut App) -> bool {
        replacement(Slot::SessionRow, &row_ctx(state, id, ROOM, cx), cx).is_some()
    }

    /// How many badges chat `id`'s row wears.
    fn badges(state: &Entity<AppState>, id: &str, cx: &mut App) -> usize {
        frames(Slot::SessionRow, &row_ctx(state, id, ROOM, cx), cx).len()
    }

    /// The contract's `ctx.session` is what the window really hands over.
    #[test]
    fn the_session_a_slot_gets_is_the_documented_one() {
        let mut state = AppState::new();
        state.chats = vec![chat("c1", "Fix login")];
        let session = session_ctx(&state, "c1").unwrap();
        let mut keys: Vec<&str> = session.as_object().unwrap().keys().map(String::as_str).collect();
        let mut fields = halterio_customize::slots::SESSION_FIELDS.to_vec();
        keys.sort_unstable();
        fields.sort_unstable();
        assert_eq!(keys, fields);
        assert!(session["status"].is_string());
        // To the minute, so a row's view isn't built again every second.
        assert_eq!(session["updated"].as_i64().unwrap() % 60, 0);
    }

    #[gpui::test]
    fn a_replacement_that_returns_nil_or_fails_hands_the_place_back(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let (state, host) = host(
                &[("c1", "Fix login"), ("c2", "Skip me"), ("b1", "Break 1"), ("b2", "Break 2"), ("b3", "Break 3")],
                checked::Records::default(),
                cx,
            );
            host.update(cx, |host, cx| {
                host.set_items(vec![item("rows", "r1")], cx);
                host.load_source(
                    "rows",
                    "r1",
                    r###"
                    halterio.hide { ".session-row-agent" }
                    halterio.place { at = ".session-row", replace = function(ctx)
                      if ctx.session.title == "Skip me" then return nil end
                      if string.find(ctx.session.title, "Break") then error("boom") end
                      assert(ctx.row.height == 37 and ctx.row.selected == false and ctx.row.compact == false)
                      return ui.row { ui.icon { "chat" }, ui.text { ctx.session.title } }
                    end }
                    halterio.place { at = ".session-row", after = function(ctx) return ui.text { "badge" } end }
                    "###,
                    cx,
                );
            });
            // It draws in place of the row's lines...
            assert!(replaces_row(&state, "c1", cx));
            assert!(hidden(Element::SessionRowAgent, cx));
            assert!(!hidden(Element::NewSessionMark, cx));
            // ...beside its own badge, which is not a replacement.
            assert_eq!(badges(&state, "c1", cx), 1);
            // nil: Halterio's own lines draw.
            assert!(!replaces_row(&state, "c2", cx));
            assert_eq!(host.read(cx).runtime("rows").unwrap().failures, 0);
            // A failure: Halterio's own lines draw, and it's counted.
            assert!(!replaces_row(&state, "b1", cx));
            assert_eq!(host.read(cx).runtime("rows").unwrap().failures, 1);
            assert!(replaces_row(&state, "c1", cx), "the rows that work still draw");
            // Three failures turn it off: every place is Halterio's again,
            // and what it hid is back.
            assert!(!replaces_row(&state, "b2", cx));
            assert!(!replaces_row(&state, "b3", cx));
            assert!(!replaces_row(&state, "c1", cx));
            assert_eq!(badges(&state, "c1", cx), 0);
            assert!(!hidden(Element::SessionRowAgent, cx));
            // Nothing replaces the other places.
            assert!(header_replacement(&state, cx).is_none());
        });
    }

    #[gpui::test]
    fn a_page_is_offered_while_its_customization_runs(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let (_state, host) = host(&[("c1", "Fix login")], checked::Records::default(), cx);
            assert!(pages(cx).is_empty());
            host.update(cx, |host, cx| {
                host.set_items(vec![item("dash", "d1"), item("notes", "n1")], cx);
                host.load_source(
                    "dash",
                    "d1",
                    r###"halterio.page { title = "Dashboard", icon = "home", build = function(ctx)
                           return ui.text { "Coming soon…" }
                         end }"###,
                    cx,
                );
                host.load_source(
                    "notes",
                    "n1",
                    r###"halterio.page { title = "Notes", build = function(ctx) return ui.text { "n" } end }"###,
                    cx,
                );
            });
            let offered = pages(cx);
            assert_eq!(
                offered.iter().map(|p| (p.id.as_str(), p.title.as_str(), p.glyph)).collect::<Vec<_>>(),
                vec![("dash", "Dashboard", crate::icons::HOME), ("notes", "Notes", crate::icons::LIST)]
            );
            assert_eq!(page_of(offered[0].handle, cx).unwrap().id, "dash");
            assert_ne!(offered[0].handle, offered[1].handle);
            assert_ne!(page_handle("dash"), panel_handle("dash"));
            // Its body builds for the page's `ctx`.
            let ctx = json!({ "session": null, "project": "app" });
            assert_eq!(frames(Slot::Page, &ctx, cx).len(), 2);
            // Turned off (the engine lists it no more): its item goes.
            host.update(cx, |host, cx| host.set_items(vec![item("notes", "n1")], cx));
            assert_eq!(pages(cx).len(), 1);
            assert!(page_of(page_handle("dash"), cx).is_none());
        });
    }

    #[gpui::test]
    fn code_that_fails_its_check_never_draws(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let (state, host) = host(&[("c1", "Fix login")], checked::Records::default(), cx);
            host.update(cx, |host, cx| {
                host.set_items(vec![item("half", "h1")], cx);
                // The header works; the row names a node there isn't.
                host.load_source(
                    "half",
                    "h1",
                    r###"
                    halterio.hide { "#new-session-mark" }
                    halterio.place { at = "#chat-composer", after = function(ctx) return ui.text { "ok" } end }
                    halterio.place { at = ".session-row", replace = function(ctx) return ui.nope { } end }
                    "###,
                    cx,
                );
            });
            let runtime = host.read(cx).runtime("half").unwrap().clone();
            assert!(runtime.error.as_deref().unwrap().starts_with(".session-row: "), "{:?}", runtime.error);
            // None of it draws or hides: not the part that would have worked.
            assert!(composer_chips(&state, "c1", 0.0, 0.0, cx).is_none());
            assert!(!replaces_row(&state, "c1", cx));
            assert!(!hidden(Element::NewSessionMark, cx));
            // New code that fails is the agent's to fix: no update broke it.
            assert!(host.read(cx).broke_on_update("half").is_none());
        });
    }

    #[gpui::test]
    fn the_same_code_failing_under_a_new_halterio_broke_on_the_update(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let records = checked::Records::default().remembering("clock", "h1", "0.1.0");
            let (state, host) = host(&[("c1", "Fix login")], records, cx);
            let source = r###"halterio.place { at = "#chat-composer", after = function(ctx) return ui.nope { } end }"###;
            host.update(cx, |host, cx| {
                host.set_items(vec![item("clock", "h1")], cx);
                host.load_source("clock", "h1", source, cx);
            });
            let broke = host.read(cx).broke_on_update("clock").cloned().unwrap();
            assert!(broke.reason.contains("worked with Halterio 0.1.0"), "{}", broke.reason);
            assert!(broke.prompt.contains("clock") && broke.prompt.contains("#chat-composer"), "{}", broke.prompt);
            assert!(composer_chips(&state, "c1", 0.0, 0.0, cx).is_none());
            let report = host.read(cx).report_of("clock");
            assert_eq!(report["loaded"], false);
            assert!(report["brokeOnUpdate"].as_str().unwrap().contains("0.1.0"));

            // The agent edits it (a new hash) and it works: it's on, the
            // record moves to this Halterio, and nothing says "broke".
            host.update(cx, |host, cx| {
                host.set_items(vec![item("clock", "h2")], cx);
                assert!(host.broke_on_update("clock").is_none(), "an edit is a new try");
                host.load_source(
                    "clock",
                    "h2",
                    r###"halterio.place { at = "#chat-composer", after = function(ctx) return ui.text { "12:00" } end }"###,
                    cx,
                );
            });
            assert!(host.read(cx).runtime("clock").unwrap().error.is_none());
            assert!(host.read(cx).broke_on_update("clock").is_none());
            // Breaking it again by hand, under the same Halterio, is not an update's doing.
            host.update(cx, |host, cx| host.load_source("clock", "h2", source, cx));
            assert!(host.read(cx).broke_on_update("clock").is_none());
        });
    }
}
