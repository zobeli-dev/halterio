//! Settings → Cloud (docs/design/cloud-device.md "Product shape"): the
//! user's Cloud — one device in every list, with its own projects and
//! providers, where every session runs on its own machine that sleeps when
//! idle. The cloud provider accounts it all runs in come first (`provider`),
//! then the Cloud computers and sandboxes made there, then GitHub for the
//! repositories projects point at. Cloud's Codex and Claude Code accounts
//! are managed in Settings → Providers with Cloud picked. Every call here is
//! local IPC — this device's engine talks to the edge with the user's bearer;
//! no session machine is dialed.
//! The page is rebuilt on every visit, so status is read once per open and
//! after each action; only settling sessions or a turn-off are re-checked.

use std::time::Duration;

use chrono::Utc;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};

use halterio_proto::{
    CloudComputer, CloudComputers, CloudProviderUse, CloudState, CloudStatus,
    GithubConnectProgress, GithubConnectState, GithubDeviceFlow, VaultProvider, VaultStatus,
};
use halterio_rpc::methods;

use crate::cloud::{self, CloudAction, ProviderLink};
use crate::cloud_providers as providers;
use crate::popover::{self, Loadable};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// Settings → Cloud → How agents use Cloud.
mod agent_use;
/// Settings → Cloud → a computer's "Sign in to Claude".
mod claude_sign_in;
/// Settings → Cloud → Cloud provider.
mod provider;
/// Settings → Cloud → Sandboxes.
mod sandboxes;

enum GithubFlow {
    Idle,
    Starting,
    Waiting {
        flow: GithubDeviceFlow,
        copied: bool,
    },
    Failed(SharedString),
}

/// What the Cloud page last read, so a later visit paints at once and
/// revalidates in place instead of flashing loading states.
#[derive(Default)]
struct CloudPageCache {
    vault: Option<VaultStatus>,
}

impl gpui::Global for CloudPageCache {}

/// Read which devices are Cloud computers into [`AppState`], for pages that
/// show them apart from other devices (Settings → Providers).
pub fn refresh_cloud_computers(state: &Entity<AppState>, cx: &mut gpui::App) {
    if !state.read(cx).cloud_offered() {
        return;
    }
    let Some(engine) = state.read(cx).engine().cloned() else {
        return;
    };
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let Ok(list) = engine
            .client()
            .call_as::<CloudComputers>(methods::CLOUD_COMPUTERS, serde_json::json!({}))
            .await
        else {
            return;
        };
        state
            .update(cx, |state, cx| {
                state.set_cloud_computers(&list);
                state.see_cloud_use(list.r#use.as_ref(), cx);
                cx.notify();
            })
            .ok();
    })
    .detach();
}

/// One size of a new Cloud computer: "4 cores, 8 GB", and what its provider
/// asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AddSize {
    id: String,
    label: String,
    price: Option<String>,
}

/// What the Cloud page asks of the window around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudPageEvent {
    /// A Cloud computer's "Sign in": Settings → Providers aimed at its
    /// engine (this device id), where each agent signs in on that machine.
    SignInOn(String),
    /// "See what’s running": the Cloud page.
    OpenCloudOverview,
    /// "Your own server": Settings → Remote access, on its form for
    /// connecting to another computer.
    PairServer,
}

impl gpui::EventEmitter<CloudPageEvent> for CloudPage {}

pub struct CloudPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    status: Loadable<CloudStatus>,
    vault: Loadable<VaultStatus>,
    busy: Option<CloudAction>,
    github: GithubFlow,
    /// Vault call in flight per row, so its button reads busy.
    vault_busy: Option<SharedString>,
    error: Option<SharedString>,
    status_task: Option<Task<()>>,
    recheck_task: Option<Task<()>>,
    vault_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    vault_action_task: Option<Task<()>>,
    github_task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    /// Only the GitHub block, for a host with its own heading: first-run
    /// setup's GitHub step.
    github_only: bool,
    /// Cloud computers (docs/design/cloud-computer.md);
    /// `None` hides the section (not loaded, unavailable, an older engine).
    computers: Option<CloudComputers>,
    /// This engine's paired hosts: id → state (`connected`, `offline`, …).
    paired: std::collections::HashMap<String, String>,
    /// Whether each computer has a Claude sign-in (`claude_sign_in`).
    claude: claude_sign_in::ClaudeSignIns,
    /// The computer (or `"add"`) whose action is in flight.
    computer_busy: Option<String>,
    /// The method of that action, for its busy label.
    computer_busy_method: Option<&'static str>,
    /// Asked to delete, waiting for the second click.
    confirm_delete: Option<String>,
    /// Added from here: connect this engine once it runs.
    connect_when_ready: std::collections::HashSet<String>,
    /// The size picked for "Add" (its default until then).
    add_size: Option<String>,
    size_select: widgets::SelectState,
    computers_task: Option<Task<()>>,
    computers_poll: Option<Task<()>>,
    computer_task: Option<Task<()>>,
    /// The engine the reads came from. Sign-in's switch replaces it with
    /// the synced runtime, whose answers belong to a different account.
    engine: Option<crate::state::EngineHandle>,
    /// The cloud provider section: what is open and on its way there. The
    /// connections themselves are [`AppState`]'s.
    providers: provider::ProviderSettings,
    /// Cloud sandboxes: what the edge says of them and each engine's
    /// switches.
    sandboxes: sandboxes::SandboxSettings,
    /// How agents use Cloud: what is typed and on its way to the edge. The
    /// setting itself is [`AppState`]'s.
    agent_use: agent_use::AgentUse,
    _observe: Subscription,
    _agent_use: Subscription,
}

impl CloudPage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |this: &mut Self, _, cx| this.on_state_changed(cx));
        // Paint what is known (the last status any surface read, this page's
        // last vault read), then revalidate.
        let status = state
            .read(cx)
            .cloud_status
            .clone()
            .map_or(Loadable::Idle, Loadable::Ready);
        let cache = cx.try_global::<CloudPageCache>();
        let vault = cache
            .and_then(|cache| cache.vault.clone())
            .map_or(Loadable::Idle, Loadable::Ready);
        let (agent_use, typed) = agent_use::AgentUse::new(cx);
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            status,
            vault,
            busy: None,
            github: GithubFlow::Idle,
            vault_busy: None,
            error: None,
            status_task: None,
            recheck_task: None,
            vault_task: None,
            action_task: None,
            vault_action_task: None,
            github_task: None,
            copy_task: None,
            github_only: false,
            computers: None,
            paired: Default::default(),
            claude: Default::default(),
            computer_busy: None,
            computer_busy_method: None,
            confirm_delete: None,
            connect_when_ready: Default::default(),
            add_size: None,
            size_select: widgets::SelectState::default(),
            computers_task: None,
            computers_poll: None,
            computer_task: None,
            engine: None,
            providers: Default::default(),
            sandboxes: Default::default(),
            agent_use,
            _observe: observe,
            _agent_use: typed,
        };
        page.sync_agent_use(cx);
        page.load_status(cx);
        page.load_providers(cx);
        page.load_computers(cx);
        page.load_sandboxes(cx);
        if page.cloud_id().is_some() {
            page.load_vault(cx);
        }
        page
    }

    /// Just the GitHub connection (and whatever stops Cloud working),
    /// where setup asks for it.
    pub fn new_github_only(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut page = Self::new(state, cx);
        page.github_only = true;
        page
    }

    /// GitHub is connected for Cloud: its sessions can clone and push.
    pub(crate) fn github_connected(&self) -> bool {
        let (Some(cloud_id), Some(vault)) = (self.cloud_id(), self.vault.ready()) else {
            return false;
        };
        matches!(
            cloud::provider_link(vault, VaultProvider::Github, &cloud_id),
            ProviderLink::Connected { .. }
        )
    }

    fn cloud_status(&self) -> Option<&CloudStatus> {
        self.status.ready()
    }

    /// The logical Cloud device, while Cloud is on: what GitHub is
    /// authorized for (it covers every session machine).
    fn cloud_id(&self) -> Option<String> {
        self.cloud_status()
            .filter(|status| cloud::account_enabled(status))
            .and_then(|status| status.device_id.clone())
    }

    /// Sessions and chat titles live in `AppState`; repaint when they move.
    /// A replaced engine (signing in swaps the local runtime for the synced
    /// one) is asked everything afresh: what the old one said, like "Cloud
    /// needs a signed-in account", no longer holds.
    fn on_state_changed(&mut self, cx: &mut Context<Self>) {
        let engine_changed = match (self.state.read(cx).engine(), &self.engine) {
            (Some(engine), Some(seen)) => !engine.same_connection(seen),
            (Some(_), None) => true,
            (None, _) => false,
        };
        if engine_changed {
            self.status = Loadable::Idle;
            self.vault = Loadable::Idle;
            self.github = GithubFlow::Idle;
            self.error = None;
            self.load_status(cx);
            self.load_providers(cx);
        }
        self.sync_agent_use(cx);
        cx.notify();
    }

    // ---- loads ----

    fn load_status(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.status = Loadable::Error(crate::user_error::engine_unavailable(self.state.read(cx)).into());
            return;
        };
        self.engine = Some(engine.clone());
        if !matches!(self.status, Loadable::Ready(_)) {
            self.status = Loadable::Loading;
        }
        self.status_task = Some(cx.spawn(async move |this, cx| {
            let result = cloud::fetch_status(engine).await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(status) => page.apply_status(status, cx),
                    // A failed re-read keeps the painted status, and a
                    // settling one keeps being followed.
                    Err(error) if matches!(page.status, Loadable::Ready(_)) => {
                        page.error = Some(crate::user_error::describe("check Cloud", error).into());
                        page.schedule_recheck(cx);
                    }
                    Err(error) if error.starts_with("unknown method") => {
                        page.status =
                            Loadable::Error("This version of Halterio can’t manage Cloud yet.".into())
                    }
                    Err(error) => {
                        page.status =
                            Loadable::Error(crate::user_error::describe("check Cloud", error))
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Take a `CloudStatus` (a read or an action's reply): publish it for
    /// every device list, load what depends on the device existing, and
    /// re-check slowly while it settles.
    fn apply_status(&mut self, status: CloudStatus, cx: &mut Context<Self>) {
        let had_device = self.cloud_id();
        let enabled = cloud::account_enabled(&status);
        self.state.update(cx, |state, cx| {
            state.set_cloud_status(status.clone(), cx);
            if enabled {
                state.refresh_cloud_sessions(cx);
                state.refresh_cloud_repos(cx);
            }
        });
        self.status = Loadable::Ready(status);
        let has_device = self.cloud_id();
        if has_device.is_some() && (had_device != has_device || self.vault.ready().is_none()) {
            self.load_vault(cx);
        }
        self.schedule_recheck(cx);
        // With a cloud provider connected, Cloud is part of the account; one
        // not set up yet is set up now (no machine starts until a chat runs
        // on it).
        if self
            .cloud_status()
            .is_some_and(|status| status.available && status.state == CloudState::Off)
        {
            self.run(CloudAction::Enable, cx);
        }
    }

    /// Only turning Cloud off settles on its own (every session machine is
    /// stopped and deleted) and is re-read until it lands; a
    /// settled account is never polled. Sessions are followed by `AppState`.
    fn schedule_recheck(&mut self, cx: &mut Context<Self>) {
        let recheck = self
            .cloud_status()
            .and_then(|status| cloud::account_recheck_after(status.state));
        self.recheck_task = recheck.map(|after| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(after).await;
                this.update(cx, |page, cx| page.load_status(cx)).ok();
            })
        });
    }

    fn load_vault(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if !matches!(self.vault, Loadable::Ready(_)) {
            self.vault = Loadable::Loading;
        }
        self.vault_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<VaultStatus>(methods::VAULT_STATUS, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(vault) => {
                        cx.default_global::<CloudPageCache>().vault = Some(vault.clone());
                        page.vault = Loadable::Ready(vault);
                    }
                    Err(error) if matches!(page.vault, Loadable::Ready(_)) => {
                        page.error = Some(crate::user_error::rpc("check your connections", &error).into());
                    }
                    Err(error) => page.vault = Loadable::Error(crate::user_error::rpc("check your connections", &error)),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    // ---- lifecycle ----

    fn run(&mut self, action: CloudAction, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = Some(action);
        self.error = None;
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<CloudStatus>(action.method(), serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                page.busy = None;
                match result {
                    Ok(status) => {
                        if action == CloudAction::Delete {
                            page.vault = Loadable::Idle;
                            page.github = GithubFlow::Idle;
                            page.github_task = None;
                            cx.default_global::<CloudPageCache>().vault = None;
                        }
                        page.apply_status(status, cx);
                    }
                    Err(error) => {
                        page.error =
                            Some(crate::user_error::describe(action_name(action), error).into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- Cloud computers ----

    /// The computers and this engine's paired hosts; re-read every few
    /// seconds while one settles or waits to be connected.
    fn load_computers(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.computers_task = Some(cx.spawn(async move |this, cx| {
            let computers = engine
                .client()
                .call_as::<CloudComputers>(methods::CLOUD_COMPUTERS, serde_json::json!({}))
                .await;
            #[derive(serde::Deserialize)]
            struct Hosts {
                hosts: Vec<crate::remote_access::RemoteHost>,
            }
            let hosts = engine
                .client()
                .call_as::<Hosts>(methods::LIST_REMOTE_HOSTS, serde_json::json!({}))
                .await
                .map(|hosts| hosts.hosts)
                .unwrap_or_default();
            this.update(cx, |page, cx| {
                page.paired = hosts.into_iter().map(|h| (h.id, h.state)).collect();
                if let Ok(list) = &computers {
                    page.state.update(cx, |state, cx| {
                        state.set_cloud_computers(list);
                        state.see_cloud_use(list.r#use.as_ref(), cx);
                    });
                }
                match computers {
                    Ok(list) if list.available => page.computers = Some(list),
                    // An older engine or an edge without them: no section.
                    Ok(_) => page.computers = None,
                    Err(error) if page.computers.is_some() => {
                        page.error = Some(
                            crate::user_error::describe("check Cloud computers", error).into(),
                        );
                    }
                    Err(_) => page.computers = None,
                }
                page.after_computers(cx);
                // A computer that came up can now say who uses sandboxes.
                page.load_sandbox_switches(cx);
                page.load_claude_sign_ins(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn after_computers(&mut self, cx: &mut Context<Self>) {
        let Some(list) = self.computers.clone() else {
            self.computers_poll = None;
            return;
        };
        let known: std::collections::HashSet<_> = list.computers.iter().map(|c| c.id.clone()).collect();
        self.connect_when_ready.retain(|id| known.contains(id));
        let ready_to_connect = list
            .computers
            .iter()
            .find(|c| c.is_ready() && self.connect_when_ready.contains(&c.id) && !self.is_paired(c))
            .map(|c| c.id.clone());
        if let Some(id) = ready_to_connect
            && self.computer_busy.is_none()
        {
            self.connect_when_ready.remove(&id);
            self.connect_computer(id, cx);
        }
        let settling = list.computers.iter().any(|c| c.is_busy()) || !self.connect_when_ready.is_empty();
        self.computers_poll = settling.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                this.update(cx, |page, cx| page.load_computers(cx)).ok();
            })
        });
    }

    /// Fixtures: the Cloud computers and this engine's paired hosts (id,
    /// state) as the engine would answer.
    pub fn fixture_computers(
        &mut self,
        list: CloudComputers,
        paired: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let status = self.state.read(cx).cloud_status.clone();
        self.status = status.map_or(Loadable::Idle, Loadable::Ready);
        self.computers = Some(list);
        self.paired = paired.into_iter().collect();
        cx.notify();
    }

    /// Fixtures: the end of the page.
    pub fn fixture_scroll_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Fixtures: the add row's size menu, open.
    pub fn fixture_open_sizes(&mut self, cx: &mut Context<Self>) {
        self.size_select.open(self.picked_size(&self.add_sizes(cx)));
        cx.notify();
    }

    fn is_paired(&self, computer: &CloudComputer) -> bool {
        computer
            .device_id
            .as_ref()
            .is_some_and(|id| self.paired.contains_key(id))
    }

    /// One call for a computer (or `"add"`); the list is re-read after.
    fn computer_call(
        &mut self,
        key: String,
        method: &'static str,
        params: serde_json::Value,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.computer_busy.is_some() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.computer_busy = Some(key);
        self.computer_busy_method = Some(method);
        self.confirm_delete = None;
        self.error = None;
        self.computer_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |page, cx| {
                page.computer_busy = None;
                page.computer_busy_method = None;
                match result {
                    Ok(reply) => {
                        if method == methods::CLOUD_COMPUTER_ADD
                            && let Some(id) = reply["id"].as_str()
                        {
                            page.connect_when_ready.insert(id.to_string());
                        }
                    }
                    Err(error) => {
                        page.error = Some(crate::user_error::rpc(what, &error).into())
                    }
                }
                page.load_computers(cx);
                // What each provider has in it changed with them.
                if method == methods::CLOUD_COMPUTER_ADD || method == methods::CLOUD_COMPUTER_DELETE
                {
                    page.load_providers(cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The sizes a new computer may have: the ones the edge's list of
    /// computers names, which leaves out those too small to be one, with the
    /// price of the connection it goes to. None while that connection has
    /// none of them (the list is from before it was picked).
    fn add_sizes(&self, cx: &gpui::App) -> Vec<AddSize> {
        let state = self.state.read(cx);
        let connection = state
            .cloud_providers()
            .and_then(|list| providers::connection_for(list, CloudProviderUse::Computers))
            .filter(|connection| !connection.machines.is_empty());
        let Some(list) = &self.computers else {
            return Vec::new();
        };
        list.machines
            .iter()
            .filter_map(|size| {
                let (label, price) = match connection {
                    Some(connection) => {
                        let size = connection.machines.iter().find(|m| m.id == size.id)?;
                        (size.label(), size.price.clone())
                    }
                    None => (size.label(), size.price.clone()),
                };
                Some(AddSize {
                    id: size.id.clone(),
                    label,
                    price,
                })
            })
            .collect()
    }

    /// The place in `sizes` of the one "Add" makes: the picked one, else the
    /// default, else the smallest.
    fn picked_size(&self, sizes: &[AddSize]) -> usize {
        let at = |id: &str| sizes.iter().position(|size| size.id == id);
        self.add_size
            .as_deref()
            .and_then(at)
            .or_else(|| at("default"))
            .unwrap_or(0)
    }

    /// The size "Add" makes. `None` when the edge names none (it then makes
    /// its default).
    fn add_machine(&self, cx: &gpui::App) -> Option<AddSize> {
        let sizes = self.add_sizes(cx);
        sizes.get(self.picked_size(&sizes)).cloned()
    }

    /// Why no computer can be added now, or `None`: nothing that runs them
    /// is connected, or the account for new ones needs reconnecting. An edge
    /// from before providers says nothing about it.
    fn add_refusal(&self, cx: &gpui::App) -> Option<String> {
        const NONE_TO_CONNECT: &str =
            "New Cloud computers aren’t available for this account yet.";
        let state = self.state.read(cx);
        if state.cloud_unoffered() {
            return Some(NONE_TO_CONNECT.into());
        }
        let list = state.cloud_providers()?;
        let Some(connection) = providers::connection_for(list, CloudProviderUse::Computers) else {
            let able: Vec<String> = list
                .providers
                .iter()
                .filter(|p| p.runs(CloudProviderUse::Computers))
                .map(|p| p.name.clone())
                .collect();
            return Some(match able.as_slice() {
                [] => NONE_TO_CONNECT.into(),
                able => format!("Connect {} above to add one.", providers::or_list(able)),
            });
        };
        (connection.status == halterio_proto::CloudProviderStatus::NeedsReconnect).then(|| {
            format!(
                "Reconnect {} above to add one.",
                providers::provider_name(Some(list), &connection.provider)
            )
        })
    }

    fn add_computer(&mut self, cx: &mut Context<Self>) {
        let params = match self.add_machine(cx) {
            Some(size) => serde_json::json!({ "machine": size.id }),
            None => serde_json::json!({}),
        };
        self.computer_call(
            "add".into(),
            methods::CLOUD_COMPUTER_ADD,
            params,
            "add a Cloud computer",
            cx,
        );
    }

    /// A computer's size, as the connection it is at names it: its provider's
    /// sizes, else the list's. Nothing for the default at an older edge.
    fn computer_size(&self, computer: &CloudComputer, cx: &gpui::App) -> Option<String> {
        let state = self.state.read(cx);
        let at = computer
            .provider
            .as_deref()
            .and_then(|provider| state.cloud_providers()?.connection(provider))
            .and_then(|c| c.machines.iter().find(|size| size.id == computer.machine))
            .map(|size| size.label());
        let listed = || {
            let list = self.computers.as_ref()?;
            let size = list
                .machines
                .iter()
                .find(|size| size.id == computer.machine)?;
            Some(size.label())
        };
        at.or_else(listed).or_else(|| {
            // A size that isn't offered any more.
            (computer.machine != "default" && !computer.machine.is_empty())
                .then(|| format!("{} computer", computer.machine))
        })
    }

    /// Move a running computer to the latest release (HC13). Its engine
    /// restarts if the release changed; this engine redials it after.
    fn update_computer(&mut self, id: String, cx: &mut Context<Self>) {
        self.computer_call(
            id.clone(),
            methods::CLOUD_COMPUTER_UPDATE,
            serde_json::json!({ "id": id }),
            "update the Cloud computer",
            cx,
        );
    }

    fn connect_computer(&mut self, id: String, cx: &mut Context<Self>) {
        self.computer_call(
            id.clone(),
            methods::CLOUD_COMPUTER_CONNECT,
            serde_json::json!({ "id": id }),
            "connect to the Cloud computer",
            cx,
        );
    }

    // ---- GitHub's credential ----

    fn authorized_with(&self, provider: VaultProvider, cloud_id: &str) -> Vec<String> {
        self.vault.ready().map_or_else(
            || vec![cloud_id.to_string()],
            |vault| cloud::authorized_with(vault, provider, cloud_id),
        )
    }

    /// Stop `provider` being used on Cloud. A credential that other devices
    /// still use only loses Cloud's access; otherwise it is removed.
    fn disconnect(&mut self, provider: VaultProvider, cx: &mut Context<Self>) {
        let Some(cloud_id) = self.cloud_id() else {
            return;
        };
        let others: Vec<String> = self
            .vault
            .ready()
            .and_then(|vault| cloud::connection(vault, provider))
            .map(|c| {
                c.authorized_devices
                    .iter()
                    .filter(|d| **d != cloud_id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let (method, params) = if others.is_empty() {
            (
                methods::VAULT_DISCONNECT,
                serde_json::json!({ "provider": provider.as_str() }),
            )
        } else {
            (
                methods::VAULT_AUTHORIZE,
                serde_json::json!({ "provider": provider.as_str(), "authorizedDevices": others }),
            )
        };
        self.vault_call(provider.as_str().into(), method, params, cx);
    }

    /// Allow an already-stored credential on the Cloud device.
    fn authorize(&mut self, provider: VaultProvider, cx: &mut Context<Self>) {
        let Some(cloud_id) = self.cloud_id() else {
            return;
        };
        let params = serde_json::json!({
            "provider": provider.as_str(),
            "authorizedDevices": self.authorized_with(provider, &cloud_id),
        });
        self.vault_call(
            provider.as_str().into(),
            methods::VAULT_AUTHORIZE,
            params,
            cx,
        );
    }

    /// One credential mutation whose reply is the fresh `VaultStatus`.
    fn vault_call(
        &mut self,
        row: SharedString,
        method: &'static str,
        params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.vault_busy.is_some() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.vault_busy = Some(row);
        self.error = None;
        self.vault_action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call_as::<VaultStatus>(method, params).await;
            this.update(cx, |page, cx| {
                page.vault_busy = None;
                match result {
                    Ok(vault) => page.vault = Loadable::Ready(vault),
                    Err(error) => page.error = Some(crate::user_error::rpc("save the change", &error).into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---- GitHub device flow ----

    fn start_github(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(cloud_id)) =
            (self.state.read(cx).engine().cloned(), self.cloud_id())
        else {
            return;
        };
        let devices = self.authorized_with(VaultProvider::Github, &cloud_id);
        self.github = GithubFlow::Starting;
        self.error = None;
        self.github_task = Some(cx.spawn(async move |this, cx| {
            let started = engine
                .client()
                .call_as::<GithubDeviceFlow>(
                    methods::GITHUB_CONNECT_START,
                    serde_json::json!({ "authorizedDevices": devices }),
                )
                .await;
            let flow = match started {
                Ok(flow) => flow,
                Err(error) => {
                    this.update(cx, |page, cx| {
                        page.github = GithubFlow::Failed(crate::user_error::rpc("connect GitHub", &error).into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let interval = Duration::from_secs(flow.interval_secs.max(1));
            let expires_at = flow.expires_at;
            let flow_id = flow.flow_id.clone();
            if this
                .update(cx, |page, cx| {
                    page.github = GithubFlow::Waiting {
                        flow,
                        copied: false,
                    };
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            // Poll until GitHub answers. Dropping this task (Cancel, or the
            // page closing) stops it.
            let mut failures = 0;
            let outcome = loop {
                cx.background_executor().timer(interval).await;
                if expires_at > 0 && Utc::now().timestamp_millis() > expires_at {
                    break Err("The code expired before it was approved.".to_string());
                }
                let polled = engine
                    .client()
                    .call_as::<GithubConnectProgress>(
                        methods::GITHUB_CONNECT_POLL,
                        serde_json::json!({ "flowId": flow_id }),
                    )
                    .await;
                match polled {
                    Ok(progress) => match progress.state {
                        GithubConnectState::Pending => failures = 0,
                        GithubConnectState::Connected => break Ok(()),
                        GithubConnectState::Failed => {
                            break Err(progress.error.unwrap_or_else(|| {
                                "GitHub didn’t approve the connection.".into()
                            }));
                        }
                    },
                    // Ride out a blip; give up when GitHub stays unreachable.
                    Err(error) => {
                        failures += 1;
                        if failures >= 3 {
                            break Err(crate::user_error::rpc("connect GitHub", &error));
                        }
                    }
                }
            };
            this.update(cx, |page, cx| {
                match outcome {
                    Ok(()) => {
                        page.github = GithubFlow::Idle;
                        page.load_vault(cx);
                        // Projects on these repositories can now run on Cloud.
                        page.state
                            .update(cx, |state, cx| state.refresh_cloud_repos(cx));
                    }
                    Err(message) => page.github = GithubFlow::Failed(message.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn cancel_github(&mut self, cx: &mut Context<Self>) {
        self.github_task = None;
        self.github = GithubFlow::Idle;
        cx.notify();
    }

    fn copy_github_code(&mut self, cx: &mut Context<Self>) {
        let GithubFlow::Waiting { flow, copied } = &mut self.github else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(flow.user_code.clone()));
        *copied = true;
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                if let GithubFlow::Waiting { copied, .. } = &mut page.github {
                    *copied = false;
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Open GitHub's code page, with the code already on the clipboard.
    fn open_github(&mut self, cx: &mut Context<Self>) {
        let GithubFlow::Waiting { flow, .. } = &self.github else {
            return;
        };
        let uri = flow.verification_uri.clone();
        self.copy_github_code(cx);
        crate::settings::accounts::open_login_url(&uri, cx);
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

/// The browser sign-in call and brand for a subscription provider.
fn action_name(action: CloudAction) -> &'static str {
    match action {
        CloudAction::Enable => "turn on Cloud",
        CloudAction::Delete => "turn off Cloud",
    }
}

impl popover::ScrollRailHost for CloudPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

// ---- rendering ----

/// A settings action with keyboard focus and an accessible role. Disabled
/// actions dim and drop their click.
fn action(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    tone: widgets::ActionTone,
    label: impl Into<SharedString>,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.accent;
    widgets::text_action(theme, tone, label)
        .id(id)
        .tab_index(0)
        .role(gpui::Role::Button)
        .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
        .when(!enabled, |el| el.opacity(0.5).cursor_default())
}

/// The 36px brand tile the Providers page uses for a row's identity.
fn tile(theme: &Theme, icon_path: &'static str, tint: Option<gpui::Hsla>) -> gpui::Div {
    div()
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
        )
}

fn text(color: gpui::Hsla, copy: impl Into<SharedString>) -> AnyElement {
    div()
        .text_color(color)
        .child(copy.into())
        .into_any_element()
}

/// A filled action that leaves the app: its label, then the way-out glyph.
fn external_action(
    theme: &Theme,
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    action(theme, id, widgets::ActionTone::Filled, label, true).child(
        crate::icons::icon(crate::icons::ARROW_UP_RIGHT)
            .size(px(12.0))
            .text_color(theme.text_muted),
    )
}

/// Row body: tile, title over meta, actions on the trailing edge.
fn row(
    theme: &Theme,
    first: bool,
    leading: Option<gpui::Div>,
    title: &str,
    meta: Vec<AnyElement>,
    note: Option<SharedString>,
    actions: Vec<AnyElement>,
) -> gpui::Div {
    let note = note.map(|note| text(theme.text_faint, note));
    noted_row(theme, first, leading, title, meta, note, actions)
}

/// [`row`] with a note of any colour (a Cloud computer's disk warning).
fn noted_row(
    theme: &Theme,
    first: bool,
    leading: Option<gpui::Div>,
    title: &str,
    meta: Vec<AnyElement>,
    note: Option<AnyElement>,
    actions: Vec<AnyElement>,
) -> gpui::Div {
    widgets::card_row(theme, first)
        .children(leading)
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .child(widgets::row_title(theme, title.to_string()))
                .when(!meta.is_empty(), |el| {
                    el.child(widgets::meta_line(theme, meta))
                })
                .when_some(note, |el, note| el.child(widgets::meta_line(theme, vec![note]))),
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

fn busy_meta(theme: &Theme, key: &'static str, label: impl Into<SharedString>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(crate::loaders::ring_spinner(key, 12.0, theme.text_muted))
        .child(label.into())
        .into_any_element()
}

impl CloudPage {
    /// Cloud's own row, shown only when there's something to say: it can't
    /// be reached or used, it's being set up, or it failed. Cloud is simply
    /// on once a cloud provider is connected, which its own section says.
    fn render_status(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let leading = Some(tile(theme, crate::icons::CLOUD, None));
        let status = match &self.status {
            Loadable::Idle | Loadable::Loading => return None,
            Loadable::Error(error) => {
                let copy = error.clone();
                let retry = action(
                    theme,
                    "cloud-status-retry",
                    widgets::ActionTone::Filled,
                    "Retry",
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.status = Loadable::Idle;
                    this.load_status(cx);
                }))
                .into_any_element();
                return Some(
                    widgets::section_card(theme)
                        .mt(px(28.0))
                        .child(row(
                            theme,
                            true,
                            leading,
                            "Cloud",
                            vec![text(theme.danger_muted.opacity(0.9), copy)],
                            None,
                            vec![retry],
                        ))
                        .into_any_element(),
                );
            }
            Loadable::Ready(status) => status.clone(),
        };
        let busy = self.busy;
        // Signed in with nothing connected: the provider section says so.
        if !status.available && status.provider.is_some() {
            return None;
        }
        if !status.available {
            return Some(
                widgets::section_card(theme)
                    .mt(px(28.0))
                    .child(row(
                        theme,
                        true,
                        leading,
                        "Cloud",
                        vec![text(
                            theme.text_muted,
                            "Cloud needs a signed-in account with sync turned on.",
                        )],
                        None,
                        Vec::new(),
                    ))
                    .into_any_element(),
            );
        }
        let mut actions: Vec<AnyElement> = Vec::new();
        let meta: Vec<AnyElement> = if let Some(action) = busy {
            vec![busy_meta(theme, "cloud-status-busy", action.busy_label())]
        } else {
            match status.state {
                CloudState::Deleting => vec![busy_meta(
                    theme,
                    "cloud-status-settling",
                    cloud::account_state_label(CloudState::Deleting),
                )],
                CloudState::Error => {
                    let retry_with = cloud::retry_action(&status);
                    actions.push(
                        action(
                            theme,
                            "cloud-retry",
                            widgets::ActionTone::Filled,
                            "Retry",
                            true,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.run(retry_with, cx)))
                        .into_any_element(),
                    );
                    vec![text(
                        theme.danger_muted.opacity(0.9),
                        status
                            .error
                            .clone()
                            .unwrap_or_else(|| "Something went wrong with Cloud.".into()),
                    )]
                }
                // Ready (or about to be set up): nothing to say.
                _ => return None,
            }
        };
        Some(
            widgets::section_card(theme)
                .mt(px(28.0))
                .child(row(theme, true, leading, "Cloud", meta, None, actions))
                .into_any_element(),
        )
    }

    fn disconnect_action(
        &self,
        theme: &Theme,
        provider: VaultProvider,
        label: &'static str,
        idle: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        action(
            theme,
            SharedString::from(format!("disconnect-{}", provider.as_str())),
            widgets::ActionTone::QuietDanger,
            if busy { "Removing…" } else { label },
            idle,
        )
        .when(idle, |el| {
            el.on_click(cx.listener(move |this, _, _, cx| this.disconnect(provider, cx)))
        })
        .into_any_element()
    }

    /// GitHub, for the repositories Cloud sessions clone and push to. Always
    /// shown while signed in; with Cloud off it is dimmed and says why.
    fn render_github(
        &mut self,
        cloud_id: Option<&str>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let vault = self.vault.ready().filter(|v| v.available).cloned();
        if !self.cloud_status().is_some_and(|status| status.available) {
            return None;
        }
        let idle = self.vault_busy.is_none();
        let busy = self.vault_busy.as_deref() == Some(VaultProvider::Github.as_str());
        let mut meta: Vec<AnyElement> = Vec::new();
        let mut actions: Vec<AnyElement> = Vec::new();
        // Connected: which repositories Cloud reaches, chosen on GitHub.
        let mut repositories: Option<AnyElement> = None;
        let connect = |label: &'static str, enabled: bool, cx: &mut Context<Self>| {
            action(
                theme,
                "github-connect",
                widgets::ActionTone::Filled,
                label,
                enabled,
            )
            .when(enabled, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.start_github(cx)))
            })
            .into_any_element()
        };
        let link = match (cloud_id, vault.as_ref()) {
            (Some(cloud_id), Some(vault)) => {
                Some(cloud::provider_link(vault, VaultProvider::Github, cloud_id))
            }
            _ => None,
        };
        match (&self.github, &link) {
            (_, None) if cloud_id.is_none() => {
                meta.push(text(theme.text_muted, "Turn on Cloud to connect GitHub."));
                actions.push(connect("Connect", false, cx));
            }
            (_, None) => {
                meta.push(busy_meta(theme, "github-loading", "Checking GitHub…"));
            }
            (GithubFlow::Starting, _) => {
                meta.push(busy_meta(theme, "github-starting", "Contacting GitHub…"));
            }
            (GithubFlow::Waiting { .. }, _) => {
                meta.push(busy_meta(
                    theme,
                    "github-waiting",
                    "Waiting for you to approve on GitHub…",
                ));
                actions.push(
                    action(
                        theme,
                        "github-cancel",
                        widgets::ActionTone::Quiet,
                        "Cancel",
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_github(cx)))
                    .into_any_element(),
                );
            }
            (GithubFlow::Failed(message), _) => {
                meta.push(text(theme.danger_muted.opacity(0.9), message.clone()));
                actions.push(connect("Try again", true, cx));
            }
            (GithubFlow::Idle, Some(ProviderLink::Connected { account })) => {
                meta.push(text(
                    theme.text_muted,
                    account.clone().unwrap_or_else(|| "Connected".into()),
                ));
                if let Some(url) = vault.as_ref().and_then(|v| v.github_install_url.clone()) {
                    let repos = self.state.read(cx).cloud_repos.clone();
                    repositories = Some(self.render_repositories(repos, url, theme, cx));
                }
                actions.push(self.disconnect_action(
                    theme,
                    VaultProvider::Github,
                    "Disconnect",
                    idle,
                    busy,
                    cx,
                ));
            }
            (GithubFlow::Idle, Some(ProviderLink::NeedsReconnect { account })) => {
                meta.push(text(theme.warning_muted.opacity(0.9), "Needs reconnect"));
                if let Some(account) = account {
                    meta.push(text(theme.text_muted, account.clone()));
                }
                actions.push(connect("Reconnect", true, cx));
            }
            // Connected for other devices only: connecting just lets Cloud
            // use it (no new sign-in).
            (GithubFlow::Idle, Some(ProviderLink::NotAuthorized { account })) => {
                if let Some(account) = account {
                    meta.push(text(theme.text_muted, account.clone()));
                }
                actions.push(
                    action(
                        theme,
                        "github-authorize",
                        widgets::ActionTone::Filled,
                        if busy { "Connecting…" } else { "Connect" },
                        idle,
                    )
                    .when(idle, |el| {
                        el.on_click(
                            cx.listener(|this, _, _, cx| this.authorize(VaultProvider::Github, cx)),
                        )
                    })
                    .into_any_element(),
                );
            }
            (GithubFlow::Idle, Some(_)) => {
                meta.push(text(theme.text_muted, "Not connected"));
                actions.push(connect("Connect", true, cx));
            }
        }
        let code = match &self.github {
            GithubFlow::Waiting { flow, copied } => {
                Some(self.render_github_code(flow, *copied, theme, cx))
            }
            _ => None,
        };
        let enabled = cloud_id.is_some();
        let block = widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                row(
                    theme,
                    true,
                    Some(tile(theme, crate::icons::GITHUB_MARK, None)),
                    "GitHub",
                    meta,
                    None,
                    actions,
                )
                .when(!enabled, |el| el.opacity(0.6)),
            )
            .children(code)
            .children(repositories);
        if self.github_only {
            return Some(block.into_any_element());
        }
        Some(widgets::section(theme, "GitHub", block).into_any_element())
    }

    /// The repositories Cloud sessions can open — the GitHub App's reach —
    /// newest push first, each under its owner's avatar; choosing them
    /// happens on GitHub, and refresh re-reads the list after.
    fn render_repositories(
        &self,
        repos: Option<Vec<halterio_proto::GithubRepo>>,
        install_url: String,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SHOWN: usize = 6;
        let mut repos = repos;
        if let Some(repos) = repos.as_mut() {
            repos.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at));
        }
        let summary = match &repos {
            None => "Checking which repositories Cloud can open…".to_string(),
            Some(repos) if repos.is_empty() => {
                "None yet: choose the repositories Cloud sessions can open.".to_string()
            }
            Some(repos) if repos.len() == 1 => "Cloud sessions can open 1 repository.".to_string(),
            Some(repos) => format!("Cloud sessions can open {} repositories.", repos.len()),
        };
        let refreshing = self.state.read(cx).cloud_repos_refreshing();
        let refresh = div()
            .id("github-repos-refresh")
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label("Check repositories again")
            .cursor_pointer()
            .hover(|style| style.bg(crate::theme::ink(0.05)))
            .when(!refreshing, |el| {
                el.on_click(cx.listener(|this, _, _, cx| {
                    this.state
                        .update(cx, |state, cx| state.refresh_cloud_repos(cx));
                }))
            })
            .child(if refreshing {
                crate::loaders::ring_spinner("github-repos-refreshing", 14.0, theme.text_muted)
                    .into_any_element()
            } else {
                crate::icons::icon(crate::icons::REFRESH)
                    .size(px(16.0))
                    .text_color(theme.text_muted)
                    .into_any_element()
            });
        let header = row(
            theme,
            false,
            Some(tile(theme, crate::icons::GIT_BRANCH, None)),
            "Repositories",
            vec![text(theme.text_muted, summary)],
            None,
            vec![
                refresh.into_any_element(),
                external_action(theme, "github-install", "Choose on GitHub")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::accounts::open_login_url(&install_url, cx);
                    }))
                    .into_any_element(),
            ],
        );
        let list = repos.unwrap_or_default();
        let more = list.len().saturating_sub(SHOWN);
        let rows = list.iter().take(SHOWN).enumerate().map(|(ix, repo)| {
            let owner = repo.full_name.split('/').next().unwrap_or_default();
            widgets::card_row(theme, false)
                .min_h(px(40.0))
                .py(px(8.0))
                .flex_nowrap()
                .gap(px(12.0))
                // Under the header's tile, so the list reads as its children.
                .pl(px(8.0))
                .child(crate::pull_request_media::avatar(
                    owner,
                    SharedString::from(format!("cloud-repo-avatar-{ix}")),
                    20.0,
                    theme,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::typography::ui_rems(widgets::ROW_TITLE_SIZE))
                        .text_color(theme.text)
                        .child(SharedString::from(repo.full_name.clone())),
                )
                .when(repo.private, |row| {
                    row.child(widgets::badge(theme, "Private"))
                })
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .child(header)
            .children(rows)
            .when(more > 0, |el| {
                el.child(
                    widgets::card_row(theme, false)
                        .min_h(px(36.0))
                        .py(px(8.0))
                        .pl(px(8.0))
                        .child(text(theme.text_muted, format!("and {more} more"))),
                )
            })
            .into_any_element()
    }

    /// The device-flow step, a row of the GitHub block: what to do, the code
    /// (a click copies it), and the way to GitHub, which copies it too.
    fn render_github_code(
        &self,
        flow: &GithubDeviceFlow,
        copied: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let code = div()
            .id("github-user-code")
            .flex_none()
            .h(px(32.0))
            .px(px(12.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(widgets::select_fill(theme, false))
            .cursor_pointer()
            .hover(|s| s.bg(widgets::select_fill(theme, true)))
            .tab_index(0)
            .role(gpui::Role::Button)
            .aria_label(format!("Copy GitHub code {}", flow.user_code))
            .on_click(cx.listener(|this, _, _, cx| this.copy_github_code(cx)))
            .child(
                div()
                    .font_family(theme.font_mono.clone())
                    .text_size(crate::typography::ui_rems(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(flow.user_code.clone())),
            )
            .child(
                crate::icons::icon(if copied {
                    crate::icons::CHECK
                } else {
                    crate::icons::COPY
                })
                .size(px(14.0))
                .text_color(if copied { theme.text } else { theme.text_muted }),
            );
        row(
            theme,
            false,
            Some(tile(theme, crate::icons::KEY_MINIMALISTIC, None)),
            "Enter this code on GitHub",
            vec![text(
                theme.text_muted,
                "Approve Halterio there; this page moves on by itself.",
            )],
            None,
            vec![
                code.into_any_element(),
                external_action(theme, "github-open", "Open GitHub")
                    .on_click(cx.listener(|this, _, _, cx| this.open_github(cx)))
                    .into_any_element(),
            ],
        )
        .into_any_element()
    }
}

/// How a Cloud computer's row reads its state.
fn computer_state_label(computer: &CloudComputer) -> &'static str {
    computer_state_label_for(&computer.state)
}

pub(crate) fn computer_state_label_for(state: &str) -> &'static str {
    match state {
        "provisioning" => "Setting up\u{2026}",
        "starting" => "Starting\u{2026}",
        "updating" => "Updating Halterio\u{2026}",
        "stopping" => "Stopping\u{2026}",
        "deleting" => "Deleting\u{2026}",
        "stopped" => "Stopped",
        "ready" => "Running",
        "error" => "Needs attention",
        _ => "Unknown",
    }
}

impl CloudPage {
    /// Settings → Cloud → Cloud computers: each one with its state and what
    /// can be done, and adding one. No limit stops that, except an older
    /// edge's.
    fn render_computers(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.computers.clone()?;
        // An edge from before cloud providers, where this account has none.
        if list.limit == 0 && list.computers.is_empty() {
            return None;
        }
        let busy = self.computer_busy.clone();
        let now_ms = Utc::now().timestamp_millis();
        let mut card = widgets::section_card(theme).mt_0();
        for (ix, computer) in list.computers.iter().enumerate() {
            let id = computer.id.clone();
            let mine = busy.as_deref() == Some(id.as_str());
            let paired = computer
                .device_id
                .as_ref()
                .and_then(|device| self.paired.get(device))
                .cloned();
            let mut meta: Vec<AnyElement> = Vec::new();
            let can_update = computer.can_update_to(list.latest_version.as_deref());
            // Stopped long enough that the provider will soon delete its disk (HC5).
            let disk = crate::cloud_computers::stopped_disk_notice(computer, now_ms);
            let disk_tone = if disk.is_some_and(|d| d.warning) {
                theme.warning_muted.opacity(0.9)
            } else {
                theme.text_muted
            };
            if computer.is_busy() || mine {
                let label = match self.computer_busy_method {
                    _ if !(mine && computer.is_ready()) => computer_state_label(computer),
                    Some(methods::CLOUD_COMPUTER_UPDATE) => computer_state_label_for("updating"),
                    Some(methods::CLOUD_COMPUTER_STOP) => computer_state_label_for("stopping"),
                    _ => "Connecting\u{2026}",
                };
                meta.push(busy_meta(theme, "cloud-computer-busy", label));
            } else if computer.state == "error" {
                meta.push(text(
                    theme.danger_muted.opacity(0.9),
                    computer
                        .error
                        .clone()
                        .unwrap_or_else(|| "Something went wrong with this Cloud computer.".into()),
                ));
            } else {
                match disk {
                    Some(disk) => meta.push(text(disk_tone, disk.stopped())),
                    None => meta.push(text(theme.text_muted, computer_state_label(computer))),
                }
                if computer.is_ready() {
                    meta.push(text(
                        theme.text_muted,
                        match paired.as_deref() {
                            Some("connected") => "Connected to this computer",
                            Some(_) => "Paired with this computer",
                            None => "Not connected to this computer",
                        },
                    ));
                }
                if let Some(version) = &computer.version {
                    meta.push(text(theme.text_muted, widgets::halterio_version(version)));
                }
                if let (true, Some(latest)) = (can_update, list.latest_version.as_deref()) {
                    meta.push(text(theme.text_muted, format!("{latest} available")));
                }
            }
            if let Some(size) = self.computer_size(computer, cx) {
                meta.push(text(theme.text_muted, size));
            }
            if let Some(provider) = &computer.provider {
                meta.push(text(
                    theme.text_muted,
                    self.state.read(cx).cloud_provider_name(provider),
                ));
            }
            let mut actions: Vec<AnyElement> = Vec::new();
            let idle = busy.is_none() && !computer.is_busy();
            let stopped = matches!(computer.state.as_str(), "stopped" | "error");
            // One filled button per row, for its main action; the rest are
            // text (`widgets::ActionTone`).
            let main = if computer.is_ready() && paired.is_none() {
                "connect"
            } else if stopped {
                "start"
            } else if can_update {
                "update"
            } else {
                "sign-in"
            };
            let tone = |name: &str| {
                if name == main {
                    widgets::ActionTone::Filled
                } else {
                    widgets::ActionTone::Quiet
                }
            };
            if computer.is_ready() && paired.is_none() {
                let target = id.clone();
                actions.push(
                    action(theme, ("cloud-computer-connect", ix), tone("connect"), "Connect", idle)
                        .on_click(cx.listener(move |this, _, _, cx| this.connect_computer(target.clone(), cx)))
                        .into_any_element(),
                );
            }
            if can_update {
                let target = id.clone();
                actions.push(
                    action(theme, ("cloud-computer-update", ix), tone("update"), "Update", idle)
                        .debug_selector(|| "cloud-computer-update".into())
                        .on_click(cx.listener(move |this, _, _, cx| this.update_computer(target.clone(), cx)))
                        .into_any_element(),
                );
            }
            // Agents sign in on the machine itself (docs/design/agent-sign-in.md
            // §3.4): Providers aimed at this computer's engine. Asked for
            // when the computer says it has no Claude sign-in.
            if let (true, Some(_), Some(device)) =
                (computer.is_ready(), paired.as_ref(), computer.device_id.clone())
            {
                let missing = self.claude.missing(&device);
                actions.push(
                    action(
                        theme,
                        ("cloud-computer-sign-in", ix),
                        if missing {
                            tone("sign-in")
                        } else {
                            widgets::ActionTone::Quiet
                        },
                        if missing {
                            "Sign in to Claude"
                        } else {
                            "Agent sign-ins"
                        },
                        idle,
                    )
                    .debug_selector(|| "cloud-computer-sign-in".into())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(CloudPageEvent::SignInOn(device.clone()))
                    }))
                    .into_any_element(),
                );
            }
            if computer.is_ready() {
                let target = id.clone();
                actions.push(
                    action(theme, ("cloud-computer-stop", ix), widgets::ActionTone::Quiet, "Stop", idle)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.computer_call(
                                target.clone(),
                                methods::CLOUD_COMPUTER_STOP,
                                serde_json::json!({ "id": target }),
                                "stop the Cloud computer",
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
            if stopped {
                let target = id.clone();
                actions.push(
                    action(theme, ("cloud-computer-start", ix), tone("start"), "Start", idle)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.computer_call(
                                target.clone(),
                                methods::CLOUD_COMPUTER_START,
                                serde_json::json!({ "id": target }),
                                "start the Cloud computer",
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
            if !computer.is_busy() {
                let confirming = self.confirm_delete.as_deref() == Some(id.as_str());
                let target = id.clone();
                actions.push(
                    action(
                        theme,
                        ("cloud-computer-delete", ix),
                        // Red only once it asks to be confirmed.
                        if confirming {
                            widgets::ActionTone::Danger
                        } else {
                            widgets::ActionTone::QuietDanger
                        },
                        if confirming { "Delete it and its files" } else { "Delete" },
                        busy.is_none(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.confirm_delete.as_deref() == Some(target.as_str()) {
                            this.computer_call(
                                target.clone(),
                                methods::CLOUD_COMPUTER_DELETE,
                                serde_json::json!({ "id": target }),
                                "delete the Cloud computer",
                                cx,
                            );
                        } else {
                            this.confirm_delete = Some(target.clone());
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
                );
            }
            // Not while its own Start is in flight: the row says Starting.
            let disk_note = disk
                .filter(|_| !mine && !computer.is_busy())
                .map(|disk| text(disk_tone, disk.note()));
            card = card.child(noted_row(
                theme,
                ix == 0,
                Some(tile(theme, crate::icons::CLOUD, computer.is_ready().then_some(theme.accent))),
                &computer.name,
                meta,
                disk_note,
                actions,
            ));
        }
        let count = list.computers.len() as u32;
        let full = list.is_full();
        let refusal = self.add_refusal(cx);
        let many = match list.limit {
            1 => "1 Cloud computer".to_string(),
            n => format!("{n} Cloud computers"),
        };
        let (title, note): (String, SharedString) = if full {
            (
                format!("{count} of {many}"),
                format!("You can have {many}. Delete one to add another.").into(),
            )
        } else if let Some(refusal) = refusal.clone() {
            ("Add a Cloud computer".into(), refusal.into())
        } else {
            let sign_ins = list
                .r#use
                .as_ref()
                .is_some_and(|set| set.provider_sign_ins == Some(true));
            let from = self
                .state
                .read(cx)
                .cloud_providers()
                .filter(|_| sign_ins)
                .and_then(|list| {
                    let at = providers::connection_for(list, CloudProviderUse::Computers)?;
                    list.provider(&at.provider)
                })
                .filter(|info| info.agents_url.is_some());
            let about = match from {
                Some(info) => format!(
                    "A computer of your own that’s always set up. It starts with your Claude Code and Codex sign-ins from {}.",
                    info.name
                ),
                None => "A computer of your own that’s always set up. Sign in to your agents on it once in Settings → Providers.".into(),
            };
            (
                "Add a Cloud computer".into(),
                match halterio_proto::cloud_use::older_limit(list.limit).filter(|_| list.r#use.is_none()) {
                    None => about.into(),
                    Some(limit) => format!("{about} {count} of {limit} in use.").into(),
                },
            )
        };
        let offers_add = !full && refusal.is_none();
        let can_add = offers_add && busy.is_none();
        let adding = busy.as_deref() == Some("add");
        let add = action(
            theme,
            "cloud-computer-add",
            widgets::ActionTone::Solid,
            if adding { "Adding\u{2026}" } else { "Add" },
            can_add,
        )
        .when(can_add, |el| el.on_click(cx.listener(|this, _, _, cx| this.add_computer(cx))))
        .into_any_element();
        // The provider's sizes, when it has more than one, with what it asks
        // for each.
        let sizes = self.add_sizes(cx);
        let size = (offers_add && sizes.len() > 1).then(|| {
            let picked = self.picked_size(&sizes);
            let ids: Vec<String> = sizes.iter().map(|size| size.id.clone()).collect();
            widgets::select(
                "cloud-computer-size",
                "Size",
                theme,
                |page: &mut Self| &mut page.size_select,
            )
            .options(
                sizes.iter().map(|size| {
                    let option = widgets::SelectOption::new(size.label.clone());
                    match &size.price {
                        Some(price) => option.detail(price.clone()),
                        None => option,
                    }
                }),
                picked,
            )
            .width(148.0)
            .menu_width(300.0)
            .on_select(move |page, ix, _, cx| {
                page.add_size = ids.get(ix).cloned();
                cx.notify();
            })
            .render(&self.size_select, cx)
            .into_any_element()
        });
        // At the limit there's nothing to add: say so under the list instead
        // of in a row that would read as one more computer.
        let footnote = full.then(|| widgets::section_footnote(theme, title.clone(), note.clone()));
        if !full {
            card = card.child(row(
                theme,
                list.computers.is_empty(),
                Some(tile(theme, crate::icons::CLOUD, None)),
                &title,
                vec![text(theme.text_muted, note)],
                None,
                if offers_add {
                    size.into_iter().chain([add]).collect()
                } else {
                    Vec::new()
                },
            ));
        }
        // Many run already: said where one more is made, and stops nothing.
        let warning = self.state.read(cx).cloud_warning().map(str::to_owned);
        // Whose account they are in, once there are any. The warning says it
        // too.
        let billed = if warning.is_none() {
            self.billed_footnote(&list, cx)
        } else {
            None
        };
        Some(
            widgets::section(theme, "Cloud computers", card)
                .children(footnote)
                .when_some(warning, |el, warning| {
                    el.child(
                        note_line(theme, warning)
                            .text_color(theme.warning_muted)
                            .debug_selector(|| "cloud-many-running".into()),
                    )
                })
                .when_some(billed, |el, note| {
                    el.child(note_line(theme, note))
                })
                .into_any_element(),
        )
    }
}

impl CloudPage {
    /// "They run in your Boat account, and Boat bills you for them." `None`
    /// with no computer, at an edge from before providers, or with one made
    /// on Halterio's own account, which nobody bills the person for.
    fn billed_footnote(&self, list: &CloudComputers, cx: &gpui::App) -> Option<String> {
        self.state.read(cx).cloud_providers()?;
        if list.computers.iter().any(|c| c.connection_id.is_none()) {
            return None;
        }
        let mut at = list.computers.iter().filter_map(|c| c.provider.as_deref());
        let first = at.next()?;
        // At several, each row names its own.
        let name = at
            .all(|provider| provider == first)
            .then(|| self.state.read(cx).cloud_provider_name(first));
        Some(match name {
            Some(name) => providers::billed_text(Some(&name)),
            None => "They run in your accounts at these providers, which bill you for them.".into(),
        })
    }
}

/// A quiet line under a section's block, inset like its label.
fn note_line(theme: &Theme, copy: impl Into<SharedString>) -> gpui::Div {
    div()
        .px(px(8.0))
        .min_w_0()
        .text_size(crate::typography::ui_rems(12.0))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(copy.into())
}

impl Render for CloudPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let status = self.render_status(&theme, cx);
        let providers = if self.github_only {
            None
        } else {
            self.render_providers(&theme, window, cx)
        };
        let computers = if self.github_only {
            None
        } else {
            self.render_computers(&theme, cx)
        };
        let sandboxes = if self.github_only {
            None
        } else {
            self.render_sandboxes(&theme, cx)
        };
        let cloud_id = self
            .cloud_status()
            .filter(|s| s.available)
            .and_then(|_| self.cloud_id());
        let agent_use = if self.github_only {
            None
        } else {
            self.render_agent_use(&theme, cx)
        };
        let github = self.render_github(cloud_id.as_deref(), &theme, cx);
        if self.github_only {
            return div()
                .flex()
                .flex_col()
                .children(status)
                .children(github)
                .when_some(self.error.clone(), |el, message| {
                    el.child(widgets::error_strip(&theme, message))
                })
                .into_any_element();
        }
        let scrollbar = popover::rail(self, "cloud-page-scrollbar", &theme, cx);
        div()
            .id("cloud-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("cloud-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::page_column()
                                .child(widgets::page_header(&theme, "Cloud", None))
                                .child(widgets::page_subtitle(
                                    &theme,
                                    // Machines from before cloud providers
                                    // are in nobody's own account.
                                    if self.state.read(cx).cloud_providers().is_some() {
                                        "Cloud runs your sessions and your agents’ builds on machines in your own account at a cloud provider, so they keep going when your computers are off."
                                    } else {
                                        "Cloud runs your sessions and your agents’ builds on machines in the cloud, so they keep going when your computers are off."
                                    },
                                ))
                                .when_some(self.error.clone(), |el, message| {
                                    el.child(
                                        widgets::error_strip(&theme, message)
                                            .id("cloud-error")
                                            .cursor_pointer()
                                            .tab_index(0)
                                            .role(gpui::Role::Button)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.error = None;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .children(status)
                                .children(providers)
                                .children(computers)
                                .children(sandboxes)
                                .children(agent_use)
                                .children(github),
                        ),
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

    fn connection(
        provider: VaultProvider,
        status: halterio_proto::VaultConnectionStatus,
        devices: &[&str],
        account: &str,
    ) -> halterio_proto::VaultConnection {
        halterio_proto::VaultConnection {
            provider,
            status,
            authorized_devices: devices.iter().map(|d| d.to_string()).collect(),
            account: Some(account.into()),
            updated_at: 0,
            accounts: 1,
            has_active: true,
        }
    }

    /// A running, paired Cloud computer leads to its agent sign-ins
    /// (Providers aimed at its engine), as "Sign in to Claude" when it has
    /// none; an unpaired one doesn't.
    #[gpui::test]
    fn a_paired_cloud_computer_offers_sign_in(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let state = cx.new(|_| AppState::new());
        let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let asked = asked.clone();
            cx.subscribe(&page, move |_, event: &CloudPageEvent, _| {
                asked.borrow_mut().push(event.clone())
            })
            .detach();
        });
        let computer = |paired: bool, cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| {
                page.computers = Some(CloudComputers {
                    computers: vec![CloudComputer {
                        id: "cc-1".into(),
                        name: "Cloud computer".into(),
                        state: "ready".into(),
                        machine: "default".into(),
                        device_id: Some("dev-cc".into()),
                        ..Default::default()
                    }],
                    limit: 4,
                    available: true,
                    ..Default::default()
                });
                page.paired.clear();
                if paired {
                    page.paired.insert("dev-cc".into(), "connected".into());
                }
                cx.notify();
            })
        };
        computer(false, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        assert!(cx.debug_bounds("cloud-computer-sign-in").is_none());
        computer(true, cx);
        cx.update(|window, cx| window.draw(cx).clear());
        let button = cx.debug_bounds("cloud-computer-sign-in").expect("Sign in to Claude");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        assert_eq!(*asked.borrow(), vec![CloudPageEvent::SignInOn("dev-cc".into())]);
    }

    /// More than one size: they're offered next to "Add", which makes the
    /// picked one; one size, or no room left, shows no menu.
    #[gpui::test]
    fn bigger_sizes_are_offered_when_adding(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let state = cx.new(|_| AppState::new());
        let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
        let size = |id: &str, vcpu, memory_gb| halterio_proto::MachineSize {
            id: id.into(),
            vcpu,
            memory_gb,
            rate: 1.0,
            price: None,
        };
        let show = |sizes: Vec<halterio_proto::MachineSize>, computers: usize, cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| {
                page.computers = Some(CloudComputers {
                    computers: (0..computers)
                        .map(|n| CloudComputer {
                            id: format!("cc-{n}"),
                            name: "Cloud computer".into(),
                            state: "stopped".into(),
                            machine: "default".into(),
                            ..Default::default()
                        })
                        .collect(),
                    limit: 2,
                    machines: sizes,
                    available: true,
                    ..Default::default()
                });
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear());
            cx.debug_bounds("cloud-computer-size").is_some()
        };
        let both = || {
            vec![
                size("small", 2, 4),
                size("default", 4, 8),
                size("large", 8, 16),
            ]
        };
        assert!(show(both(), 1, cx));
        assert!(!show(vec![size("default", 4, 8)], 1, cx));
        assert!(!show(both(), 2, cx));
        // An edge that names no sizes: "Add" makes its default.
        assert!(!show(Vec::new(), 0, cx));
        page.read_with(cx, |page, cx| assert!(page.add_machine(cx).is_none()));

        assert!(show(both(), 0, cx));
        page.read_with(cx, |page, cx| {
            assert_eq!(page.add_machine(cx).unwrap().id, "default")
        });
        page.update(cx, |page, _| page.add_size = Some("large".into()));
        page.read_with(cx, |page, cx| {
            assert_eq!(page.add_machine(cx).unwrap().id, "large")
        });
        // Fewer sizes since the pick: the default, not a refused one.
        assert!(!show(vec![size("default", 4, 8)], 0, cx));
        page.read_with(cx, |page, cx| {
            assert_eq!(page.add_machine(cx).unwrap().id, "default")
        });
    }

    /// A running Cloud computer behind the latest release offers "Update";
    /// one on it, or with the latest unknown, doesn't; one updating shows
    /// its busy label instead.
    #[gpui::test]
    fn an_outdated_cloud_computer_offers_update(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let state = cx.new(|_| AppState::new());
        let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
        let show = |computer_state: &str, version: Option<&str>, latest: Option<&str>, cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| {
                page.computers = Some(CloudComputers {
                    computers: vec![CloudComputer {
                        id: "cc-1".into(),
                        name: "Cloud computer".into(),
                        state: computer_state.into(),
                        machine: "default".into(),
                        device_id: Some("dev-cc".into()),
                        version: version.map(str::to_owned),
                        ..Default::default()
                    }],
                    limit: 1,
                    latest_version: latest.map(str::to_owned),
                    available: true,
                    ..Default::default()
                });
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear());
            cx.debug_bounds("cloud-computer-update").is_some()
        };
        assert!(show("ready", Some("0.4.0"), Some("0.5.0"), cx));
        assert!(show("ready", None, Some("0.5.0"), cx));
        assert!(!show("ready", Some("0.5.0"), Some("0.5.0"), cx));
        assert!(!show("ready", Some("0.4.0"), None, cx));
        assert!(!show("stopped", Some("0.4.0"), Some("0.5.0"), cx));
        assert!(!show("updating", Some("0.4.0"), Some("0.5.0"), cx));
        assert_eq!(computer_state_label_for("updating"), "Updating Halterio\u{2026}");
    }

    /// Every lifecycle state and provider standing paints without a panic,
    /// with the GitHub code and the delete dialog open.
    #[gpui::test]
    fn every_state_renders(cx: &mut gpui::TestAppContext) {
        use halterio_proto::VaultConnectionStatus::{Connected, NeedsReconnect};
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(crate::settings::UiSettings::default(), dir.path(), cx);
            halterio_editor::init(cx);
            cx.set_global(Theme::default());
        });
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("mac".into());
            state.devices = serde_json::from_value(serde_json::json!([
                {"id": "mac", "name": "Studio", "platform": "macos", "lastSeenAt": null},
                {"id": "cloud-1", "name": "Cloud", "platform": "cloud", "lastSeenAt": null,
                    "capabilities": ["cloud-account"]},
            ]))
            .unwrap();
            state
        });
        let (page, cx) = cx.add_window_view(|_, cx| CloudPage::new(state.clone(), cx));
        let vaults = [
            VaultStatus {
                available: true,
                ..Default::default()
            },
            VaultStatus {
                available: true,
                connections: vec![
                    connection(
                        VaultProvider::OpenaiKey,
                        Connected,
                        &["cloud-1"],
                        "me@example.com",
                    ),
                    connection(
                        VaultProvider::AnthropicKey,
                        NeedsReconnect,
                        &["cloud-1"],
                        "me@example.com",
                    ),
                    connection(VaultProvider::Github, Connected, &["cloud-1"], "octocat"),
                ],
                devices: vec![
                    halterio_proto::VaultDevice {
                        device_id: "cloud-s1".into(),
                        kind: "cloud".into(),
                        enrolled_at: 0,
                        revoked_at: None,
                        parent_id: Some("cloud-1".into()),
                    },
                    halterio_proto::VaultDevice {
                        device_id: "old".into(),
                        kind: "laptop".into(),
                        enrolled_at: 0,
                        revoked_at: Some(1),
                        parent_id: None,
                    },
                ],
                github_install_url: Some("https://github.com/apps/halterio/installations/new".into()),
            },
            VaultStatus {
                available: true,
                connections: vec![
                    connection(VaultProvider::OpenaiKey, Connected, &["cloud-1"], "…abcd"),
                    connection(
                        VaultProvider::AnthropicKey,
                        Connected,
                        &["cloud-1"],
                        "…wxyz",
                    ),
                    connection(VaultProvider::Github, Connected, &["cloud-old"], "octocat"),
                ],
                devices: Vec::new(),
                github_install_url: None,
            },
            VaultStatus::default(),
        ];
        let states = [
            CloudState::Off,
            CloudState::Provisioning,
            CloudState::Starting,
            CloudState::Ready,
            CloudState::Sleeping,
            CloudState::Stopping,
            CloudState::Deleting,
            CloudState::Error,
        ];
        for (ix, cloud_state) in states.into_iter().enumerate() {
            for available in [true, false] {
                let vault = vaults[ix % vaults.len()].clone();
                page.update(cx, |page, cx| {
                    page.status = Loadable::Ready(CloudStatus {
                        state: cloud_state,
                        device_id: Some("cloud-1".into()),
                        error: Some("Sandbox failed to start".into()),
                        failed_action: Some(["enable", "delete"][ix % 2].into()),
                        last_active_at: Some(0),
                        awake_sessions: 2,
                        max_awake_sessions: 5,
                        available,
                        provider: [
                            Some(halterio_proto::CloudProviderState::Connected),
                            Some(halterio_proto::CloudProviderState::NeedsReconnect),
                            None,
                        ][ix % 3],
                        r#use: None,
                    });
                    page.vault = Loadable::Ready(vault);
                    page.github = match ix % 3 {
                        0 => GithubFlow::Waiting {
                            flow: GithubDeviceFlow {
                                flow_id: "f".into(),
                                user_code: "WDJB-MJHT".into(),
                                verification_uri: "https://github.com/login/device".into(),
                                interval_secs: 5,
                                expires_at: 0,
                            },
                            copied: false,
                        },
                        1 => GithubFlow::Failed("Denied".into()),
                        _ => GithubFlow::Idle,
                    };
                    let computer = |state: &str, n: u32| CloudComputer {
                        id: format!("cc-{n}"),
                        name: format!("Cloud computer {n}"),
                        state: state.into(),
                        machine: ["default", "large"][n as usize % 2].into(),
                        created_at: n.into(),
                        error: (state == "error").then(|| "The machine didn’t start in time.".into()),
                        failed_action: (state == "error").then(|| "start".into()),
                        address: Some("wss://m-28655.on.boat.dev".into()),
                        device_id: Some(format!("dev-{n}")),
                        version: (n % 3 != 0).then(|| ["0.4.0", "0.5.0"][n as usize % 2].into()),
                        // Long stopped: its disk warning renders too (HC5).
                        stopped_at: (state == "stopped").then_some(0),
                        stopped_disk_days: Some(14),
                        provider: Some("boat".into()),
                        connection_id: (n % 2 == 0).then(|| "cx-1".into()),
                        sign_ins: false,
                        screen: None,
                        warning: None,
                    };
                    let busy = if ix % 2 == 0 { "stopping" } else { "updating" };
                    let states = ["provisioning", "ready", "ready", busy, "stopped", "starting", "deleting", "error"];
                    page.computers = Some(CloudComputers {
                        computers: states.iter().take(ix % 5).zip(1..).map(|(state, n)| computer(state, n)).collect(),
                        limit: [0, 1, 2, 4, 4][ix % 5],
                        machines: [("default", 4, 8), ("large", 8, 16), ("xlarge", 16, 32)]
                            .into_iter()
                            .take(ix % 4)
                            .map(|(id, vcpu, memory_gb)| halterio_proto::MachineSize {
                                id: id.into(),
                                vcpu,
                                memory_gb,
                                rate: 1.0,
                                price: Some("$0.036 an hour".into()),
                            })
                            .collect(),
                        latest_version: (ix % 2 == 1).then(|| "0.5.0".into()),
                        r#use: None,
                        available: true,
                    });
                    page.paired = [("dev-2".to_string(), "connected".to_string())].into_iter().collect();
                    page.confirm_delete = (ix % 2 == 0).then(|| "cc-2".into());
                    page.computer_busy = (ix == 3).then(|| "cc-3".into());
                    cx.notify();
                });
                cx.update(|window, cx| window.draw(cx).clear());
            }
        }
        // A delete is followed while Deleting and stops once it lands.
        page.update(cx, |page, cx| {
            let deleting = CloudStatus {
                state: CloudState::Deleting,
                device_id: Some("cloud-1".into()),
                available: true,
                ..Default::default()
            };
            page.apply_status(deleting, cx);
            assert!(page.recheck_task.is_some(), "deleting is re-read");
            assert!(
                page.cloud_id().is_none(),
                "nothing to manage while deleting"
            );
            page.apply_status(
                CloudStatus {
                    state: CloudState::Off,
                    available: true,
                    ..Default::default()
                },
                cx,
            );
            assert!(page.recheck_task.is_none(), "off is never polled");
            let failed = CloudStatus {
                state: CloudState::Error,
                device_id: Some("cloud-1".into()),
                failed_action: Some("delete".into()),
                available: true,
                ..Default::default()
            };
            assert_eq!(cloud::retry_action(&failed), CloudAction::Delete);
            page.apply_status(failed, cx);
            assert!(page.recheck_task.is_none());
        });
        cx.update(|window, cx| window.draw(cx).clear());
        // Loading and failure before any status.
        for status in [
            Loadable::Loading,
            Loadable::Error("unknown method: CloudStatus".into()),
            Loadable::Error("edge unreachable".into()),
        ] {
            page.update(cx, |page, cx| {
                page.status = status;
                cx.notify();
            });
            cx.update(|window, cx| window.draw(cx).clear());
        }
    }
}
