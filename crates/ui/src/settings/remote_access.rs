//! Settings → Remote access (docs/design/remote-control.md §6): turn on the
//! Direct Link listener, pair a device by QR or code, approve it with
//! scopes, manage paired devices and read what they did; and, the other way
//! round, pair this computer with others ([`hosts`]).
//!
//! The listener status and paired-device presence live in the shell's
//! [`RemoteAccess`] model (the titlebar pill reads them too); the pairing
//! offer, the paired-device rows and the audit log are this page's.

use gpui::{
    AnyElement, Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use halterio_rpc::methods;

use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::remote_access::{
    AuditEntry, BindChoice, OfferTicket, Outcome, PairedDevice, PairingView, PendingPairing,
    Presence, RemoteAccess, Scope, Scopes, Status,
};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

mod account_lock;
mod delete_account;
mod finish_sync;
mod hosts;
pub use account_lock::LockConfirm;
pub use finish_sync::FinishSync;
pub use hosts::{Attempt, NearbyHost};

/// Audit rows shown at once; the engine keeps the last 500.
const AUDIT_SHOWN: usize = 50;
/// The QR code's side, quiet zone included.
const QR_SIDE: f32 = 184.0;

/// The scopes the approval sheet starts with: what the device asked for or
/// the platform default, minus terminal, admin and cloud, which the person at
/// the host always ticks themselves (design §5.3).
pub fn initial_approval_scopes(pending: &PendingPairing) -> Scopes {
    pending
        .suggested_scopes
        .iter()
        .filter(|scope| !crate::remote_access::is_opt_in(*scope))
        .collect()
}

pub struct RemoteAccessPage {
    state: Entity<AppState>,
    model: Entity<RemoteAccess>,
    scroll: widgets::PageScroll,
    bind_select: widgets::SelectState,
    filter_select: widgets::SelectState,
    port_input: Entity<ComposerInput>,
    address_input: Entity<ComposerInput>,
    /// "One address" picked but not applied yet.
    custom_bind: bool,
    /// The person chose to stay in Local ([`Self::set_local_by_choice`]).
    local_by_choice: bool,
    /// The "All interfaces" confirmation is open.
    pub(crate) confirm_all: bool,
    pub(crate) offer: Option<OfferTicket>,
    pub(crate) pairing: PairingView,
    /// The approval sheet's checkboxes, for `pairing.pending`.
    pub(crate) approval_scopes: Scopes,
    /// The person ticked "the other device shows this key" (a request made
    /// with the typed code can't be approved without it).
    pub(crate) fingerprint_checked: bool,
    approval_for: Option<String>,
    pub(crate) devices: Vec<PairedDevice>,
    /// The paired device whose scopes are open for editing.
    pub(crate) editing_scopes: Option<String>,
    /// The paired device waiting for "Revoke" to be confirmed.
    pub(crate) confirm_revoke: Option<String>,
    pub(crate) audit: Vec<AuditEntry>,
    pub(crate) audit_filter: Option<String>,
    /// The presence the device rows were last loaded for.
    loaded_presence: Option<Vec<Presence>>,
    /// Fixed "now" (fixtures and tests); `None` reads the clock.
    clock: Option<u64>,
    pub(crate) error: Option<SharedString>,
    busy: bool,
    set_task: Option<Task<()>>,
    pair_task: Option<Task<()>>,
    list_task: Option<Task<()>>,
    audit_task: Option<Task<()>>,
    device_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    tick_task: Option<Task<()>>,
    /// Computers this one paired with (RC3).
    pub(crate) hosts: hosts::HostsState,
    /// The account lock section's own state (P5).
    pub(crate) lock: account_lock::LockPageState,
    _subscriptions: Vec<Subscription>,
}

impl RemoteAccessPage {
    pub fn new(
        state: Entity<AppState>,
        model: Entity<RemoteAccess>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::build(state, model.clone(), cx);
        model.update(cx, |model, cx| model.refresh(cx));
        page.sync_from_model(cx);
        page.watch_hosts(cx);
        page
    }

    /// Fixtures: the page over fixed data, with no engine and a fixed clock.
    #[allow(clippy::too_many_arguments)]
    pub fn fixture(
        state: Entity<AppState>,
        model: Entity<RemoteAccess>,
        offer: Option<OfferTicket>,
        pairing: PairingView,
        devices: Vec<PairedDevice>,
        audit: Vec<AuditEntry>,
        now: u64,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::build(state, model.clone(), cx);
        page.clock = Some(now);
        page.offer = offer;
        page.devices = devices;
        page.audit = audit;
        page.loaded_presence = Some(model.read(cx).presence().to_vec());
        page.apply_pairing(pairing, cx);
        page.sync_inputs(cx);
        page
    }

    /// Fixtures: open one of the page's states (`revoke`, `access`, `all`).
    pub fn fixture_show(&mut self, what: &str, cx: &mut Context<Self>) {
        let second = self.active_devices().get(1).map(|d| d.id.clone());
        let first = self.active_devices().first().map(|d| d.id.clone());
        match what {
            "revoke" => self.confirm_revoke = second,
            "access" => self.editing_scopes = first,
            "all" => self.confirm_all = true,
            _ => {}
        }
        cx.notify();
    }

    /// Fixtures: scroll the page down by `y` px.
    pub fn fixture_scroll(&mut self, y: f32) {
        self.scroll.scroll.set_offset(gpui::point(px(0.0), px(-y)));
    }

    fn build(state: Entity<AppState>, model: Entity<RemoteAccess>, cx: &mut Context<Self>) -> Self {
        let port_input = cx.new(|cx| ComposerInput::new("28655", cx).with_single_line());
        let address_input = cx.new(|cx| ComposerInput::new("192.168.1.20", cx).with_single_line());
        let (hosts, host_subscriptions) = hosts::HostsState::new(cx);
        let (lock, lock_subscriptions) = account_lock::LockPageState::new(cx);
        let mut subscriptions = vec![
            cx.observe(&model, |page: &mut Self, _, cx| page.sync_from_model(cx)),
            cx.subscribe(&port_input, |page: &mut Self, _, event, cx| match event {
                ComposerInputEvent::Submitted => page.apply_port(cx),
                ComposerInputEvent::Edited => cx.notify(),
                _ => {}
            }),
            cx.subscribe(
                &address_input,
                |page: &mut Self, _, event, cx| match event {
                    ComposerInputEvent::Submitted => page.apply_address(cx),
                    ComposerInputEvent::Edited => cx.notify(),
                    _ => {}
                },
            ),
        ];
        subscriptions.extend(host_subscriptions);
        subscriptions.extend(lock_subscriptions);
        Self {
            state,
            model,
            scroll: widgets::PageScroll::default(),
            bind_select: widgets::SelectState::default(),
            filter_select: widgets::SelectState::default(),
            port_input,
            address_input,
            custom_bind: false,
            local_by_choice: false,
            confirm_all: false,
            offer: None,
            pairing: PairingView::default(),
            approval_scopes: Scopes::NONE,
            fingerprint_checked: false,
            approval_for: None,
            devices: Vec::new(),
            editing_scopes: None,
            confirm_revoke: None,
            audit: Vec::new(),
            audit_filter: None,
            loaded_presence: None,
            clock: None,
            error: None,
            busy: false,
            set_task: None,
            pair_task: None,
            list_task: None,
            audit_task: None,
            device_task: None,
            watch_task: None,
            tick_task: None,
            hosts,
            lock,
            _subscriptions: subscriptions,
        }
    }

    fn now(&self) -> u64 {
        self.clock.unwrap_or_else(crate::remote_access::unix_now)
    }

    /// Tests: move the fixed clock.
    #[cfg(test)]
    pub(crate) fn set_clock(&mut self, now: u64, cx: &mut Context<Self>) {
        self.clock = Some(now);
        self.expire(cx);
    }

    fn status(&self, cx: &gpui::App) -> Status {
        self.model.read(cx).status().cloned().unwrap_or_default()
    }

    fn engine(&self, cx: &gpui::App) -> Option<crate::state::EngineHandle> {
        self.state.read(cx).engine().cloned()
    }

    /// Escape closes this page's dialogs before it closes Settings.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.confirm_revoke.take().is_some()
            || std::mem::take(&mut self.confirm_all)
            || self.hosts.confirm_forget.take().is_some()
        {
            cx.notify();
            return true;
        }
        if self.bind_select.is_open() {
            widgets::close_select(self, |page: &mut Self| &mut page.bind_select, cx);
            return true;
        }
        if self.filter_select.is_open() {
            widgets::close_select(self, |page: &mut Self| &mut page.filter_select, cx);
            return true;
        }
        false
    }

    /// The model changed: a new status, or presence (a device connected,
    /// disconnected or was seen), which the device rows show.
    fn sync_from_model(&mut self, cx: &mut Context<Self>) {
        let (status, presence) = {
            let model = self.model.read(cx);
            (model.status().cloned(), model.presence().to_vec())
        };
        let Some(status) = status else {
            cx.notify();
            return;
        };
        if !status.listening {
            // The engine dropped the offer with the listener.
            self.offer = None;
        }
        if status.has_host() && self.clock.is_none() {
            if self.watch_task.is_none() {
                self.watch_pairing(cx);
            }
            if self.loaded_presence.as_ref() != Some(&presence) {
                self.loaded_presence = Some(presence);
                self.reload(cx);
            }
        }
        self.sync_inputs(cx);
        cx.notify();
    }

    /// Fill the port and address fields from the status, unless edited.
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let status = self.status(cx);
        let port = status.port.to_string();
        if self.port_input.read(cx).text().is_empty() && status.port != 0 {
            self.port_input
                .update(cx, |input, cx| input.set_text(port, cx));
        }
        if status.bind_choice() == BindChoice::Custom
            && self.address_input.read(cx).text().is_empty()
        {
            let bind = status.bind.clone();
            self.address_input
                .update(cx, |input, cx| input.set_text(bind, cx));
        }
    }

    // ----- listener -------------------------------------------------------

    fn set_access(&mut self, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = true;
        let model = self.model.clone();
        self.set_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<Status>(methods::SET_REMOTE_ACCESS, params)
                .await;
            this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(status) => {
                        if !status.enabled {
                            page.offer = None;
                        }
                        model.update(cx, |model, cx| model.set_status(status, cx));
                    }
                    Err(err) => {
                        page.error = Some(crate::user_error::rpc("change Remote Access", &err).into())
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// "Allow older Halterio apps" (signed rows, P4).
    fn set_allow_older_apps(&mut self, allow: bool, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.busy = true;
        let model = self.model.clone();
        self.set_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<Status>(
                    methods::SET_ALLOW_OLDER_APPS,
                    serde_json::json!({ "allow": allow }),
                )
                .await;
            this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(status) => model.update(cx, |model, cx| model.set_status(status, cx)),
                    Err(err) => {
                        page.error = Some(
                            crate::user_error::rpc("change access for older Halterio apps", &err)
                                .into(),
                        )
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The "Older apps" card: whether this computer runs commands that
    /// aren't signed, and speaks to older apps unencrypted
    /// (docs/design/one-connection-model.md §5.2, §8 P6).
    fn render_older_apps(
        &mut self,
        theme: &Theme,
        allow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let toggle = widgets::toggle_switch(theme, allow, "remote-older-apps")
            .id("remote-older-apps-toggle")
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label("Allow older Halterio apps")
            .aria_toggled(if allow {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
            .when(!self.busy, |el| {
                el.on_click(cx.listener(move |page, _, _, cx| {
                    page.set_allow_older_apps(!allow, cx)
                }))
            });
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .child(row_text(
                        theme,
                        "Allow older Halterio apps",
                        "Halterio before 0.10 doesn\u{2019}t encrypt or sign what it sends to \
                         other computers. Turn this on only while a device you use can\u{2019}t be \
                         updated: until you turn it off, a stolen sign-in could control this \
                         computer.",
                    ))
                    .child(toggle),
            )
            .into_any_element()
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.set_access(serde_json::json!({ "enabled": enabled }), cx);
    }

    fn choose_bind(&mut self, choice: BindChoice, cx: &mut Context<Self>) {
        let enabled = self.status(cx).enabled;
        self.custom_bind = choice == BindChoice::Custom;
        match choice {
            BindChoice::All => self.confirm_all = true,
            BindChoice::Custom => {}
            BindChoice::Lan | BindChoice::Tailnet => self.set_access(
                serde_json::json!({ "enabled": enabled, "bind": choice.wire() }),
                cx,
            ),
        }
        cx.notify();
    }

    fn confirm_bind_all(&mut self, cx: &mut Context<Self>) {
        self.confirm_all = false;
        let enabled = self.status(cx).enabled;
        self.set_access(
            serde_json::json!({ "enabled": enabled, "bind": "all", "confirmAll": true }),
            cx,
        );
    }

    fn apply_address(&mut self, cx: &mut Context<Self>) {
        let address = self.address_input.read(cx).text().trim().to_string();
        if address.parse::<std::net::IpAddr>().is_err() {
            self.error = Some("Enter an IP address, like 192.168.1.20.".into());
            cx.notify();
            return;
        }
        let enabled = self.status(cx).enabled;
        self.set_access(
            serde_json::json!({ "enabled": enabled, "bind": address }),
            cx,
        );
    }

    fn apply_port(&mut self, cx: &mut Context<Self>) {
        let text = self.port_input.read(cx).text().trim().to_string();
        let Some(port) = text.parse::<u16>().ok().filter(|port| *port != 0) else {
            self.error = Some("Enter a port between 1 and 65535.".into());
            cx.notify();
            return;
        };
        let enabled = self.status(cx).enabled;
        self.set_access(serde_json::json!({ "enabled": enabled, "port": port }), cx);
    }

    fn port_edited(&self, cx: &gpui::App) -> bool {
        let text = self.port_input.read(cx).text().trim();
        !text.is_empty() && text != self.status(cx).port.to_string()
    }

    // ----- pairing --------------------------------------------------------

    pub(crate) fn begin_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        self.pair_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<OfferTicket>(methods::BEGIN_PAIRING, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(offer) => {
                        page.offer = Some(offer);
                        page.start_ticking(cx);
                    }
                    Err(err) => {
                        page.error = Some(crate::user_error::rpc("start pairing", &err).into())
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn cancel_pairing(&mut self, cx: &mut Context<Self>) {
        let cancelled = self.offer.take();
        self.tick_task = None;
        if let Some(engine) = self.engine(cx) {
            self.pair_task = Some(cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call(methods::CANCEL_PAIRING, serde_json::json!({}))
                    .await;
                let Err(error) = result else {
                    return;
                };
                tracing::warn!(%error, "remote access: cancelling pairing failed");
                // The engine still accepts the code: show it again so the
                // person can see it is live and cancel again.
                this.update(cx, |page, cx| {
                    if page.offer.is_none() {
                        page.offer = cancelled;
                        page.expire(cx);
                        if page.offer.is_some() {
                            page.start_ticking(cx);
                        }
                    }
                    page.error = Some(
                        "Couldn\u{2019}t cancel pairing, so the code still works. Try again."
                            .into(),
                    );
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    /// Redraw the countdown every second while an offer or request is open.
    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        if self.clock.is_some() {
            return;
        }
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let open = this
                    .update(cx, |page, cx| {
                        page.expire(cx);
                        cx.notify();
                        page.offer.is_some() || page.pairing.pending.is_some()
                    })
                    .unwrap_or(false);
                if !open {
                    return;
                }
            }
        }));
    }

    /// Drop an offer or request whose time ran out (the engine drops its
    /// own copy at the same moment).
    fn expire(&mut self, cx: &mut Context<Self>) {
        let now = self.now();
        if self
            .offer
            .as_ref()
            .is_some_and(|offer| crate::remote_access::countdown(offer.expires_at, now).is_none())
        {
            self.offer = None;
        }
        if self.pairing.pending.as_ref().is_some_and(|pending| {
            crate::remote_access::countdown(pending.expires_at, now).is_none()
        }) {
            self.pairing.pending = None;
            self.approval_for = None;
        }
        cx.notify();
    }

    fn watch_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            let Ok(mut rx) = engine
                .client()
                .subscribe_scoped(methods::WATCH_PAIRING_REQUESTS, serde_json::json!({}))
                .await
            else {
                return;
            };
            while let Some(value) = rx.recv().await {
                let Ok(view) = serde_json::from_value::<PairingView>(value) else {
                    continue;
                };
                if this
                    .update(cx, |page, cx| page.apply_pairing(view, cx))
                    .is_err()
                {
                    return;
                }
            }
            this.update(cx, |page, _| page.watch_task = None).ok();
        }));
    }

    /// A new `WatchPairingRequests` frame. A new request resets the
    /// checkboxes to its defaults; the same one keeps the person's edits.
    pub(crate) fn apply_pairing(&mut self, view: PairingView, cx: &mut Context<Self>) {
        let request = view.pending.as_ref().map(|p| p.request_id.clone());
        if request != self.approval_for {
            self.approval_scopes = view
                .pending
                .as_ref()
                .map_or(Scopes::NONE, initial_approval_scopes);
            self.fingerprint_checked = false;
            self.approval_for = request;
        }
        if view.pending.is_some() {
            self.start_ticking(cx);
        }
        self.pairing = view;
        cx.notify();
    }

    pub(crate) fn toggle_approval_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.approval_scopes = crate::remote_access::toggle_scope(self.approval_scopes, scope);
        cx.notify();
    }

    pub(crate) fn toggle_fingerprint_checked(&mut self, cx: &mut Context<Self>) {
        self.fingerprint_checked = !self.fingerprint_checked;
        cx.notify();
    }

    /// Whether Approve does anything: a request made with the typed code
    /// waits for the key check (security review R-12).
    pub(crate) fn can_approve(&self) -> bool {
        self.pairing
            .pending
            .as_ref()
            .is_some_and(|p| !p.confirm_fingerprint || self.fingerprint_checked)
    }

    pub(crate) fn approve(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pairing.pending.clone() else {
            return;
        };
        if !self.can_approve() {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let params = serde_json::json!({
            "requestId": pending.request_id,
            "scopes": self.approval_scopes,
            "fingerprintConfirmed": pending.confirm_fingerprint && self.fingerprint_checked,
        });
        self.pair_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::APPROVE_PAIRING, params).await;
            this.update(cx, |page, cx| {
                match result {
                    Ok(_) => {
                        page.offer = None;
                        page.pairing.pending = None;
                        page.approval_for = None;
                        crate::toast::success(cx, format!("{} is paired.", pending.name));
                        page.reload(cx);
                    }
                    Err(halterio_rpc::RpcError::Capability(code))
                        if code == halterio_rpc::capability_errors::ACCOUNT_LOCK_REFUSED =>
                    {
                        page.error = Some(
                            "Couldn\u{2019}t pair: account lock hasn\u{2019}t approved this device. Approve it on one of your devices first."
                                .into(),
                        );
                    }
                    Err(err) => page.error = Some(crate::user_error::describe("pair", err).into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(crate) fn reject(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pairing.pending.take() else {
            return;
        };
        self.offer = None;
        self.approval_for = None;
        if let Some(engine) = self.engine(cx) {
            self.pair_task = Some(cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call(
                        methods::REJECT_PAIRING,
                        serde_json::json!({ "requestId": pending.request_id }),
                    )
                    .await;
                if let Err(err) = result {
                    this.update(cx, |page, cx| {
                        page.error = Some(crate::user_error::rpc("decline the request", &err).into());
                        cx.notify();
                    })
                    .ok();
                }
            }));
        }
        cx.notify();
    }

    // ----- paired devices and activity ------------------------------------

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        self.list_task = Some(cx.spawn(async move |this, cx| {
            #[derive(serde::Deserialize)]
            struct Devices {
                devices: Vec<PairedDevice>,
            }
            let result = engine
                .client()
                .call_as::<Devices>(methods::LIST_PAIRED_DEVICES, serde_json::json!({}))
                .await;
            this.update(cx, |page, cx| {
                if let Ok(list) = result {
                    page.devices = list.devices;
                }
                page.reload_audit(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn reload_audit(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let params = match &self.audit_filter {
            Some(device) => serde_json::json!({ "deviceId": device }),
            None => serde_json::json!({}),
        };
        self.audit_task = Some(cx.spawn(async move |this, cx| {
            #[derive(serde::Deserialize)]
            struct Entries {
                entries: Vec<AuditEntry>,
            }
            let result = engine
                .client()
                .call_as::<Entries>(methods::LIST_REMOTE_AUDIT, params)
                .await;
            this.update(cx, |page, cx| {
                if let Ok(list) = result {
                    page.audit = list.entries;
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn set_audit_filter(&mut self, device: Option<String>, cx: &mut Context<Self>) {
        self.audit_filter = device;
        self.reload_audit(cx);
        cx.notify();
    }

    /// The audit rows the filter lets through, newest first.
    pub(crate) fn visible_audit(&self) -> impl Iterator<Item = &AuditEntry> {
        self.audit
            .iter()
            .filter(|entry| {
                self.audit_filter
                    .as_deref()
                    .is_none_or(|device| entry.device_id == device)
            })
            .take(AUDIT_SHOWN)
    }

    pub(crate) fn toggle_device_scope(
        &mut self,
        device_id: &str,
        scope: Scope,
        cx: &mut Context<Self>,
    ) {
        let Some(device) = self.devices.iter_mut().find(|d| d.id == device_id) else {
            return;
        };
        device.scopes = crate::remote_access::toggle_scope(device.scopes, scope);
        let params = serde_json::json!({ "deviceId": device_id, "scopes": device.scopes });
        if let Some(engine) = self.engine(cx) {
            self.device_task = Some(cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call(methods::UPDATE_PAIRED_DEVICE, params)
                    .await;
                this.update(cx, |page, cx| {
                    if let Err(err) = result {
                        page.error = Some(crate::user_error::describe("change access", err).into());
                        page.reload(cx);
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    pub(crate) fn request_revoke(&mut self, device_id: String, cx: &mut Context<Self>) {
        self.confirm_revoke = Some(device_id);
        cx.notify();
    }

    pub(crate) fn cancel_revoke(&mut self, cx: &mut Context<Self>) {
        self.confirm_revoke = None;
        cx.notify();
    }

    pub(crate) fn confirm_revoke(&mut self, cx: &mut Context<Self>) {
        let Some(device_id) = self.confirm_revoke.take() else {
            return;
        };
        if self.editing_scopes.as_deref() == Some(device_id.as_str()) {
            self.editing_scopes = None;
        }
        // Gone from the list right away; the reload confirms it.
        if let Some(device) = self.devices.iter_mut().find(|d| d.id == device_id) {
            device.revoked = true;
            device.connections = 0;
        }
        if let Some(engine) = self.engine(cx) {
            self.device_task = Some(cx.spawn(async move |this, cx| {
                let result = engine
                    .client()
                    .call(
                        methods::REVOKE_PAIRED_DEVICE,
                        serde_json::json!({ "deviceId": device_id }),
                    )
                    .await;
                this.update(cx, |page, cx| {
                    if let Err(err) = result {
                        page.error = Some(crate::user_error::describe("revoke access", err).into());
                    }
                    page.reload(cx);
                    cx.notify();
                })
                .ok();
            }));
        }
        cx.notify();
    }

    /// Paired devices that still have access, connected first.
    pub(crate) fn active_devices(&self) -> Vec<&PairedDevice> {
        let mut devices: Vec<_> = self.devices.iter().filter(|d| !d.revoked).collect();
        devices.sort_by(|a, b| {
            (b.connections > 0)
                .cmp(&(a.connections > 0))
                .then(b.last_seen_at.cmp(&a.last_seen_at))
        });
        devices
    }

    fn device_name(&self, device_id: &str) -> String {
        // An event from someone who isn't paired: a blocked address, a
        // pairing request that wasn't approved.
        if device_id.is_empty() {
            return "\u{2014}".into();
        }
        self.devices
            .iter()
            .find(|d| d.id == device_id)
            .map_or_else(|| "Unknown device".into(), |d| d.name.clone())
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for RemoteAccessPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

// ----- rendering ------------------------------------------------------------

fn description(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(widgets::ROW_DESCRIPTION_SIZE))
        .line_height(crate::typography::ui_rems(16.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn row_text(
    theme: &Theme,
    title: impl Into<SharedString>,
    copy: impl Into<SharedString>,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(160.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(widgets::row_title(theme, title))
        .child(description(theme, copy))
}

fn mono(cx: &gpui::App, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .font_family(crate::typography::code_effective_family_name(cx))
        .child(text.into())
}

/// A 16px checkbox in the theme's accent.
fn checkbox(theme: &Theme, on: bool) -> gpui::Div {
    div()
        .flex_none()
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .when(on, |el| el.bg(theme.accent))
        .when(!on, |el| {
            el.border_1().border_color(theme.text_muted.opacity(0.5))
        })
        .when(on, |el| {
            el.child(
                crate::icons::icon(crate::icons::CHECK)
                    .size(px(12.0))
                    .text_color(gpui::white()),
            )
        })
}

/// The amber "Powerful" mark beside terminal and admin.
fn scope_badge(theme: &Theme, label: &'static str) -> gpui::Div {
    div()
        .flex_none()
        .px(px(6.0))
        .py(px(1.0))
        .rounded_full()
        .bg(theme.warning.opacity(0.12))
        .text_size(crate::typography::ui_rems(10.5))
        .text_color(theme.warning_muted.opacity(0.9))
        .child(SharedString::from(label))
}

/// "connected from …" → "Connected from …".
fn sentence_case(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn outcome_badge(theme: &Theme, entry: &AuditEntry) -> Option<gpui::Div> {
    let (label, color) = match entry.outcome {
        Outcome::Ok => return None,
        // The event's own words already say it ("Blocked …", "… rejected").
        Outcome::Denied if entry.event.is_some() => return None,
        Outcome::Denied => ("Denied", theme.warning_muted),
        Outcome::Error => ("Failed", theme.danger_muted),
    };
    Some(
        div()
            .flex_none()
            .px(px(6.0))
            .py(px(1.0))
            .rounded_full()
            .bg(color.opacity(0.12))
            .text_size(crate::typography::ui_rems(10.5))
            .text_color(color.opacity(0.9))
            .child(SharedString::from(label)),
    )
}

fn audit_time(at: u64, now: u64) -> String {
    let Some(when) = chrono::DateTime::from_timestamp(at as i64, 0) else {
        return String::new();
    };
    if now.saturating_sub(at) < 86_400 {
        when.with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string()
    } else {
        when.with_timezone(&chrono::Local)
            .format("%b %-d, %H:%M")
            .to_string()
    }
}

impl RemoteAccessPage {
    fn render_scope_list(
        &self,
        theme: &Theme,
        id: &'static str,
        scopes: Scopes,
        requested: Scopes,
        on_toggle: impl Fn(&mut Self, Scope, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut list = div().flex().flex_col().gap(px(2.0));
        for (ix, scope) in Scope::EVERY.into_iter().enumerate() {
            let on = scopes.contains(scope);
            let badge = crate::remote_access::scope_badge(scope);
            let toggle = on_toggle.clone();
            list = list.child(
                div()
                    .id((id, ix))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.wash(0.04)))
                    .tab_index(0)
                    .role(gpui::Role::CheckBox)
                    .aria_label(crate::remote_access::scope_label(scope))
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(|s| s.border_1().border_color(theme.accent))
                    .on_click(cx.listener(move |page, _, _, cx| toggle(page, scope, cx)))
                    .child(div().mt(px(1.0)).child(checkbox(theme, on)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(widgets::row_title(
                                        theme,
                                        crate::remote_access::scope_label(scope),
                                    ))
                                    .when_some(badge, |el, badge| el.child(scope_badge(theme, badge)))
                                    .when(badge.is_some() && requested.contains(scope) && !on, |el| {
                                        el.child(description(theme, "Requested"))
                                    }),
                            )
                            .child(description(
                                theme,
                                crate::remote_access::scope_description(scope),
                            )),
                    ),
            );
        }
        list
    }

    fn render_listener(
        &mut self,
        theme: &Theme,
        status: &Status,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = status.enabled;
        let accent = theme.accent;
        let toggle = widgets::toggle_switch(theme, enabled, "remote-access-enabled")
            .id("remote-access-enabled-toggle")
            .cursor_pointer()
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_label("Allow remote control")
            .aria_toggled(if enabled {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(move |s| s.border_2().border_color(accent).opacity(1.0))
            .when(!self.busy, |el| {
                el.on_click(cx.listener(move |page, _, _, cx| page.set_enabled(!enabled, cx)))
            });
        let choice = if self.custom_bind {
            BindChoice::Custom
        } else {
            status.bind_choice()
        };
        let selected = BindChoice::EVERY
            .iter()
            .position(|c| *c == choice)
            .unwrap_or(0);
        let bind_select = widgets::select("remote-bind", "Network", theme, |page: &mut Self| {
            &mut page.bind_select
        })
        .options(
            BindChoice::EVERY
                .iter()
                .map(|c| widgets::SelectOption::new(c.label())),
            selected,
        )
        .width(170.0)
        .menu_width(200.0)
        .on_select(|page, ix, _, cx| page.choose_bind(BindChoice::EVERY[ix], cx))
        .render(&self.bind_select, cx);

        let mut card = widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                widgets::card_row(theme, true)
                    .child(row_text(
                        theme,
                        "Allow remote control",
                        "Paired phones and computers can watch and steer sessions on this \
                         computer. Off by default; only devices you approve get in.",
                    ))
                    .child(toggle),
            )
            .child(
                widgets::card_row(theme, false)
                    .child(row_text(theme, "Network", choice.description()))
                    .child(bind_select),
            );
        if choice == BindChoice::Custom {
            card = card.child(
                widgets::card_row(theme, false)
                    .child(row_text(
                        theme,
                        "Address",
                        "An IP address of this computer.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(170.0)).child(popover::dialog_field(
                                self.address_input.clone().into_any_element(),
                            )))
                            .child(
                                widgets::text_action(theme, widgets::ActionTone::Solid, "Apply")
                                    .id("remote-address-apply")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(|page, _, _, cx| page.apply_address(cx))),
                            ),
                    ),
            );
        }
        let port_edited = self.port_edited(cx);
        card = card.child(
            widgets::card_row(theme, false)
                .child(row_text(
                    theme,
                    "Port",
                    "Changing it reconnects paired devices.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .when(port_edited, |el| {
                            el.child(
                                widgets::text_action(theme, widgets::ActionTone::Solid, "Save")
                                    .id("remote-port-save")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(|page, _, _, cx| page.apply_port(cx))),
                            )
                        })
                        .child(div().w(px(90.0)).child(popover::dialog_field(
                            self.port_input.clone().into_any_element(),
                        ))),
                ),
        );
        if enabled {
            let addresses: AnyElement = if status.listening && !status.addresses.is_empty() {
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.0))
                    .text_size(crate::typography::ui_rems(12.5))
                    .text_color(theme.text)
                    .children(status.addresses.iter().map(|a| mono(cx, a.clone())))
                    .into_any_element()
            } else {
                widgets::badge(theme, "Not listening").into_any_element()
            };
            card = card.child(
                widgets::card_row(theme, false)
                    .child(row_text(
                        theme,
                        "Listening on",
                        "Devices connect to these addresses.",
                    ))
                    .child(addresses),
            );
        }
        if let Some(fingerprint) = status.fingerprint.clone() {
            card = card.child(
                widgets::card_row(theme, false)
                    .child(row_text(
                        theme,
                        "This computer\u{2019}s key",
                        "Compare this on the other device when you pair.",
                    ))
                    .child(
                        mono(cx, fingerprint)
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text),
                    ),
            );
        }
        let mut block = div().flex().flex_col().child(card);
        if enabled && choice == BindChoice::All {
            block = block.child(widgets::warning_strip(
                theme,
                if status.tailnet {
                    "Listening on every network, public ones included: anyone who can reach \
                     this computer can try to connect. Only paired devices get in, but Tailnet \
                     keeps everyone else from reaching the port."
                } else {
                    "Listening on every network, public ones included: anyone who can reach \
                     this computer can try to connect. Only paired devices get in, but Local \
                     network or a tailnet is safer."
                },
            ));
        }
        if let Some(error) = status.error.clone().filter(|_| enabled) {
            block = block.child(widgets::error_strip(
                theme,
                format!(
                    "Remote access is on. {}",
                    crate::user_error::quiet("listen for connections", error)
                ),
            ));
        }
        block.into_any_element()
    }

    fn render_pairing(
        &mut self,
        theme: &Theme,
        status: &Status,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = self.now();
        if let Some(pending) = self.pairing.pending.clone() {
            return self.render_approval(theme, &pending, now, cx);
        }
        let Some(offer) = self.offer.clone() else {
            let can_pair = status.listening;
            return widgets::section_card(theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(theme, true)
                        .child(row_text(
                            theme,
                            "Pair a phone or computer",
                            if can_pair {
                                "Show a QR code to scan with Halterio on your phone, or a code to type on another computer."
                            } else {
                                "Turn on remote control first."
                            },
                        ))
                        .child(
                            widgets::text_action(
                                theme,
                                if can_pair {
                                    widgets::ActionTone::Solid
                                } else {
                                    widgets::ActionTone::Filled
                                },
                                "Start pairing",
                            )
                            .id("remote-pair-begin")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .when(!can_pair, |el| el.opacity(0.5).cursor_default())
                            .when(can_pair, |el| {
                                el.on_click(cx.listener(|page, _, _, cx| page.begin_pairing(cx)))
                            }),
                        ),
                )
                .into_any_element();
        };
        let left = crate::remote_access::countdown(offer.expires_at, now).unwrap_or_default();
        widgets::section_card(theme)
            .mt(px(0.0))
            .child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(24.0))
                    .child(crate::remote_access::qr_code(&offer.uri, QR_SIDE))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(widgets::row_title(
                                theme,
                                "Scan with Halterio on your phone",
                            ))
                            .child(description(theme, "Or type this code on the other device:"))
                            .child(
                                mono(cx, offer.code.clone())
                                    .mt(px(4.0))
                                    .text_size(crate::typography::ui_rems(22.0))
                                    .line_height(crate::typography::ui_rems(28.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text),
                            )
                            .child(description(
                                theme,
                                format!("Expires in {left}. Works once."),
                            ))
                            .child(
                                div().mt(px(8.0)).flex().flex_row().child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Filled,
                                        "Cancel",
                                    )
                                    .id("remote-pair-cancel")
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(
                                        cx.listener(|page, _, _, cx| page.cancel_pairing(cx)),
                                    ),
                                ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_approval(
        &mut self,
        theme: &Theme,
        pending: &PendingPairing,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let left = crate::remote_access::countdown(pending.expires_at, now).unwrap_or_default();
        let via = if pending.via == "code" {
            "typed the code"
        } else {
            "scanned the QR code"
        };
        let mut meta = vec![
            div()
                .child(SharedString::from(
                    crate::remote_access::platform_label(&pending.platform).to_string(),
                ))
                .into_any_element(),
        ];
        if !pending.app_version.is_empty() {
            meta.push(
                div()
                    .child(SharedString::from(widgets::halterio_version(&pending.app_version)))
                    .into_any_element(),
            );
        }
        meta.push(div().child(SharedString::from(via)).into_any_element());
        meta.push(
            div()
                .child(SharedString::from(format!("Answer within {left}")))
                .into_any_element(),
        );
        let host_fingerprint = self.pairing.host_fingerprint.clone();
        let fingerprint_rows = div()
            .mx(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(widgets::row_divider(theme))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(description(
                theme,
                if pending.confirm_fingerprint {
                    "It typed the code, so it couldn\u{2019}t check this computer\u{2019}s key. \
                     Compare the keys on both screens before you approve."
                } else {
                    "The device checked this computer\u{2019}s key from the QR code. Its own key, to compare:"
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap(px(16.0))
                    .child(description(theme, "Device key"))
                    .child(
                        mono(cx, pending.client_fingerprint.clone())
                            .text_size(crate::typography::ui_rems(13.0))
                            .text_color(theme.text),
                    ),
            )
            .when(pending.confirm_fingerprint, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .gap(px(16.0))
                        .child(description(theme, "This computer\u{2019}s key"))
                        .child(
                            mono(cx, host_fingerprint)
                                .text_size(crate::typography::ui_rems(13.0))
                                .text_color(theme.text),
                        ),
                )
                .child(self.render_fingerprint_check(theme, cx))
            });
        let scopes = self.render_scope_list(
            theme,
            "remote-approve-scope",
            self.approval_scopes,
            pending.suggested_scopes,
            |page, scope, cx| page.toggle_approval_scope(scope, cx),
            cx,
        );
        widgets::section_card(theme)
            .mt(px(0.0))
            .border_1()
            .border_color(theme.accent.opacity(0.35))
            .child(
                div()
                    .mx(px(16.0))
                    .py(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(widgets::row_tile(
                        theme,
                        crate::remote_access::platform_icon(&pending.platform),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(widgets::row_title(
                                theme,
                                format!("{} wants to pair", pending.name),
                            ))
                            .child(widgets::meta_line(theme, meta)),
                    ),
            )
            .child(fingerprint_rows)
            .child(
                div()
                    .mx(px(16.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(widgets::row_divider(theme))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(4.0))
                            .child(description(theme, "What it can do")),
                    )
                    .child(scopes),
            )
            .child(
                div()
                    .mx(px(16.0))
                    .py(px(12.0))
                    .border_t_1()
                    .border_color(widgets::row_divider(theme))
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        widgets::text_action(theme, widgets::ActionTone::Quiet, "Reject")
                            .id("remote-pair-reject")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(|page, _, _, cx| page.reject(cx))),
                    )
                    .child({
                        let can_approve = self.can_approve();
                        widgets::text_action(theme, widgets::ActionTone::Solid, "Approve")
                            .id("remote-pair-approve")
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .when(!can_approve, |el| el.opacity(0.5).cursor_default())
                            .when(can_approve, |el| {
                                el.on_click(cx.listener(|page, _, _, cx| page.approve(cx)))
                            })
                    }),
            )
            .into_any_element()
    }

    /// "The other device shows this key": Approve waits for it.
    fn render_fingerprint_check(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let on = self.fingerprint_checked;
        div().child(
            div()
                .id("remote-pair-fingerprint-check")
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|s| s.bg(theme.wash(0.04)))
                .tab_index(0)
                .role(gpui::Role::CheckBox)
                .aria_label("The other device shows the same key for this computer")
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible(|s| s.border_1().border_color(theme.accent))
                .on_click(cx.listener(|page, _, _, cx| page.toggle_fingerprint_checked(cx)))
                .child(checkbox(theme, on))
                .child(widgets::row_title(
                    theme,
                    "The other device shows the same key for this computer",
                )),
        )
    }

    fn render_devices(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = self.now();
        let devices: Vec<PairedDevice> = self.active_devices().into_iter().cloned().collect();
        if devices.is_empty() {
            return widgets::section_card(theme)
                .mt(px(0.0))
                .child(
                    widgets::card_row(theme, true)
                        .child(description(
                            theme,
                            "No devices yet. Pair one with a code, or sign in to Halterio on it.",
                        )),
                )
                .into_any_element();
        }
        let mut card = widgets::section_card(theme).mt(px(0.0));
        for (ix, device) in devices.into_iter().enumerate() {
            let editing = self.editing_scopes.as_deref() == Some(device.id.as_str());
            let presence: AnyElement = if device.connections > 0 {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(theme.success_muted)
                    .child(div().size(px(6.0)).rounded_full().bg(theme.success))
                    .child(SharedString::from(match device.connections {
                        1 => "Connected".to_string(),
                        n => format!("{n} connections"),
                    }))
                    .into_any_element()
            } else {
                div()
                    .child(SharedString::from(crate::remote_access::last_seen_label(
                        device.last_seen_at,
                        now,
                    )))
                    .into_any_element()
            };
            let meta = vec![
                div()
                    .child(SharedString::from(
                        crate::remote_access::platform_label(&device.platform).to_string(),
                    ))
                    .into_any_element(),
                presence,
                div()
                    .child(SharedString::from(device.origin_label()))
                    .into_any_element(),
                div()
                    .child(SharedString::from(crate::remote_access::scopes_summary(
                        device.scopes,
                    )))
                    .into_any_element(),
            ];
            let edit_id = device.id.clone();
            let revoke_id = device.id.clone();
            let mut row = div()
                .when(ix > 0, |el| {
                    el.border_t_1().border_color(widgets::row_divider(theme))
                })
                .mx(px(16.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .py(px(12.0))
                        .min_h(px(60.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(widgets::row_tile(
                            theme,
                            crate::remote_access::platform_icon(&device.platform),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.0))
                                .child(widgets::row_title(theme, device.name.clone()))
                                .child(widgets::meta_line(theme, meta)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::QuietDanger,
                                        "Revoke",
                                    )
                                    .id(("remote-device-revoke", ix))
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("Revoke {}", device.name))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.request_revoke(revoke_id.clone(), cx)
                                        },
                                    )),
                                )
                                .child(
                                    widgets::text_action(
                                        theme,
                                        widgets::ActionTone::Filled,
                                        if editing { "Done" } else { "Access" },
                                    )
                                    .id(("remote-device-access", ix))
                                    .tab_index(0)
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("Change what {} can do", device.name))
                                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                                    .on_click(cx.listener(
                                        move |page, _, _, cx| {
                                            page.editing_scopes = if page.editing_scopes.as_deref()
                                                == Some(edit_id.as_str())
                                            {
                                                None
                                            } else {
                                                Some(edit_id.clone())
                                            };
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                );
            if editing {
                let id = device.id.clone();
                row = row.child(
                    div()
                        .pb(px(12.0))
                        .pl(px(28.0))
                        .child(self.render_scope_list(
                            theme,
                            "remote-device-scope",
                            device.scopes,
                            Scopes::NONE,
                            move |page, scope, cx| page.toggle_device_scope(&id, scope, cx),
                            cx,
                        )),
                );
            }
            card = card.child(row);
        }
        card.into_any_element()
    }

    fn render_activity(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = self.now();
        let mut choices: Vec<(Option<String>, String)> = vec![(None, "All devices".into())];
        let mut known: Vec<&PairedDevice> = self.devices.iter().collect();
        known.sort_by(|a, b| a.name.cmp(&b.name));
        choices.extend(known.into_iter().map(|d| {
            let label = if d.revoked {
                format!("{} (revoked)", d.name)
            } else {
                d.name.clone()
            };
            (Some(d.id.clone()), label)
        }));
        let selected = choices
            .iter()
            .position(|(id, _)| *id == self.audit_filter)
            .unwrap_or(0);
        let ids: Vec<Option<String>> = choices.iter().map(|(id, _)| id.clone()).collect();
        let filter = widgets::select("remote-audit-filter", "Device", theme, |page: &mut Self| {
            &mut page.filter_select
        })
        .options(
            choices
                .iter()
                .map(|(_, label)| widgets::SelectOption::new(label.clone())),
            selected,
        )
        .width(170.0)
        .menu_width(220.0)
        .on_select(move |page, ix, _, cx| page.set_audit_filter(ids.get(ix).cloned().flatten(), cx))
        .render(&self.filter_select, cx);

        let rows: Vec<AuditEntry> = self.visible_audit().cloned().collect();
        let total = self
            .audit
            .iter()
            .filter(|e| {
                self.audit_filter
                    .as_deref()
                    .is_none_or(|device| e.device_id == device)
            })
            .count();
        let mut card = widgets::section_card(theme).mt(px(0.0));
        if rows.is_empty() {
            card = card
                .child(widgets::card_row(theme, true).child(description(theme, "Nothing yet.")));
        }
        let show_device = self.audit_filter.is_none();
        for (ix, entry) in rows.iter().enumerate() {
            card = card.child(
                div()
                    .mx(px(16.0))
                    .py(px(7.0))
                    .when(ix > 0, |el| {
                        el.border_t_1().border_color(widgets::row_divider(theme))
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .text_size(crate::typography::ui_rems(12.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(96.0))
                            .text_color(theme.text_muted)
                            .child(SharedString::from(audit_time(entry.at, now))),
                    )
                    .when(show_device, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .w(px(120.0))
                                .truncate()
                                .text_color(theme.text)
                                .child(SharedString::from(self.device_name(&entry.device_id))),
                        )
                    })
                    .child(if entry.event.is_some() {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text)
                            .child(SharedString::from(sentence_case(&entry.summary())))
                    } else {
                        mono(cx, entry.method.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                    })
                    .children(outcome_badge(theme, entry)),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(widgets::section_label(theme, "Activity"))
                    .child(filter),
            )
            .child(card)
            .when(total > rows.len(), |el| {
                el.child(div().px(px(8.0)).child(description(
                    theme,
                    format!("Showing the latest {} of {total}.", rows.len()),
                )))
            })
            .into_any_element()
    }

    fn render_revoke_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let device_id = self.confirm_revoke.clone()?;
        let name = self.device_name(&device_id);
        let from_account = self
            .devices
            .iter()
            .any(|d| d.id == device_id && d.from_account());
        let body = if from_account {
            "It disconnects now and leaves your Halterio account, so your other computers stop trusting it too."
        } else {
            "It disconnects now and can\u{2019}t connect again until you pair it again."
        };
        let theme = Theme::of(cx).for_popup();
        let card = popover::dialog_card(&theme)
            .id("remote-revoke-card")
            .role(gpui::Role::AlertDialog)
            .aria_label(format!("Revoke {name}"))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.cancel_revoke(cx);
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, &format!("Revoke {name}?")))
            .child(div().mt(px(8.0)).child(popover::dialog_body(&theme, body)))
            .child(dialog_buttons(
                &theme,
                ("remote-revoke-cancel", "Cancel"),
                (
                    "remote-revoke-confirm",
                    "Revoke",
                    widgets::ActionTone::Danger,
                ),
                cx.listener(|page, _, _, cx| page.cancel_revoke(cx)),
                cx.listener(|page, _, _, cx| page.confirm_revoke(cx)),
            ))
            .into_any_element();
        Some(popover::modal("remote-revoke-dialog", viewport, card))
    }

    fn render_all_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.confirm_all {
            return None;
        }
        let theme = Theme::of(cx).for_popup();
        let card = popover::dialog_card(&theme)
            .id("remote-all-card")
            .role(gpui::Role::AlertDialog)
            .aria_label("Listen on every network")
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.confirm_all = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Listen on every network?"))
            .child(div().mt(px(8.0)).child(popover::dialog_body(
                &theme,
                if self.status(cx).tailnet {
                    "Anyone on any network this computer joins, like café Wi-Fi, or the \
                     internet if it has a public address, can try to connect. Only paired \
                     devices get in, but choosing Tailnet keeps everyone else from reaching \
                     the port."
                } else {
                    "Anyone on any network this computer joins, like café Wi-Fi, or the \
                     internet if it has a public address, can try to connect. Only paired \
                     devices get in, but a narrower choice is safer."
                },
            )))
            .child(dialog_buttons(
                &theme,
                ("remote-all-cancel", "Cancel"),
                (
                    "remote-all-confirm",
                    "Listen everywhere",
                    widgets::ActionTone::Solid,
                ),
                cx.listener(|page, _, _, cx| {
                    page.confirm_all = false;
                    cx.notify();
                }),
                cx.listener(|page, _, _, cx| page.confirm_bind_all(cx)),
            ))
            .into_any_element();
        Some(popover::modal("remote-all-dialog", viewport, card))
    }
}

fn dialog_buttons(
    theme: &Theme,
    cancel: (&'static str, &'static str),
    confirm: (&'static str, &'static str, widgets::ActionTone),
    on_cancel: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_confirm: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    div()
        .mt(px(16.0))
        .flex()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .child(
            widgets::text_action(theme, widgets::ActionTone::Quiet, cancel.1)
                .id(cancel.0)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                .on_click(on_cancel),
        )
        .child(
            widgets::text_action(theme, confirm.2, confirm.1)
                .id(confirm.0)
                .tab_index(0)
                .role(gpui::Role::Button)
                .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                .on_click(on_confirm),
        )
}

impl Render for RemoteAccessPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let status = self.status(cx);
        let has_host = status.has_host();
        let viewport = window.viewport_size();
        let dialog = self
            .render_revoke_dialog(viewport, cx)
            .or_else(|| self.render_all_dialog(viewport, cx));

        let mut column = widgets::page_column()
            .child(widgets::page_header(&theme, "Remote access", None))
            .child(widgets::page_subtitle(
                &theme,
                "Control this computer from your phone or another computer, without an account.",
            ));
        // A running engine from before Direct Link (an older daemon) has
        // none of these RPCs.
        let supported = self.engine(cx).is_none_or(|engine| {
            engine
                .engine_info()
                .supports(halterio_proto::capabilities::REMOTE_LINK_V1)
        });
        // Account lock works through the account, listener on or off. While
        // it asks for something (this computer waits, a device waits, a
        // recovery code to save), it comes first, where Review lands.
        let lock_first = supported && self.lock_needs_attention(cx);
        let mut lock = supported
            .then(|| self.render_account_lock(&theme, cx))
            .flatten()
            .map(|lock| widgets::section(&theme, "Account lock", lock));
        if lock_first && let Some(lock) = lock.take() {
            column = column.child(lock);
        }
        if let Some(finish) = self.render_finish_sync(&theme, cx) {
            column = column.child(widgets::section(&theme, "Account lock", finish));
        }
        if !supported {
            column = column.child(widgets::warning_strip(
                &theme,
                "The running engine is older than remote access. Restart Halterio to use it.",
            ));
        } else {
            column = column.child(
                div()
                    .mt(px(28.0))
                    .child(self.render_listener(&theme, &status, cx)),
            );
        }
        if let Some(lock) = lock {
            column = column.child(lock);
        }
        if supported && status.enabled {
            column = column.child(widgets::section(
                &theme,
                "Pair a device",
                self.render_pairing(&theme, &status, cx),
            ));
        }
        if supported && has_host {
            column = column.child(widgets::section(
                &theme,
                "Devices",
                self.render_devices(&theme, cx),
            ));
        }
        if supported && let Some(hosts) = self.render_hosts(&theme, cx) {
            column = column.child(widgets::section(&theme, "Computers you control", hosts));
        }
        if supported && let Some(allow) = status.allow_older_apps {
            column = column.child(widgets::section(
                &theme,
                "Older apps",
                self.render_older_apps(&theme, allow, cx),
            ));
        }
        if supported && has_host {
            column = column.child(div().mt(px(32.0)).child(self.render_activity(&theme, cx)));
        }
        if let Some(delete) = self.render_delete_account(&theme, cx) {
            column = column.child(widgets::section(&theme, "Halterio account", delete));
        }

        let scrollbar = popover::rail(self, "remote-access-page-scrollbar", &theme, cx);
        div()
            .id("remote-access-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("remote-access-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(column),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .when_some(dialog, |el, dialog| el.child(dialog))
    }
}

#[cfg(test)]
mod tests;
