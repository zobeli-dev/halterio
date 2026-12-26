//! Direct Link on the desktop host (docs/design/remote-control.md §6): the
//! engine's remote-access replies as the UI reads them, the shared
//! [`RemoteAccess`] model behind Settings → Remote access, and the pairing
//! QR code.
//!
//! Most remote-access RPCs open the engine's `RemoteHost`, which creates the
//! host key on first use. Nothing here calls them until remote access is on
//! or a key already exists ([`Status::has_host`]), so an app that never
//! turns it on never mints a key.

use gpui::{
    AnyElement, Bounds, Context, Entity, Hsla, IntoElement, Pixels, Subscription, Task, canvas,
    div, fill, point, prelude::*, px, size,
};
use halterio_rpc::methods;
use serde::Deserialize;

pub use halterio_remote::{BindMode, Outcome, Scope, Scopes};

use crate::state::{AppState, EngineHandle};

/// `RemoteStatus` / `SetRemoteAccess`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    pub enabled: bool,
    /// `lan`, `tailnet`, `all` or an IP address.
    pub bind: String,
    pub port: u16,
    pub listening: bool,
    pub addresses: Vec<String>,
    pub fingerprint: Option<String>,
    /// This computer is on a tailnet.
    pub tailnet: bool,
    pub error: Option<String>,
    /// "Allow older Halterio apps": unsigned commands and queued messages
    /// run here (docs/design/one-connection-model.md §5.2). `None` from an
    /// engine from before signed rows.
    pub allow_older_apps: Option<bool>,
}

impl Status {
    /// Whether the host-backed RPCs can run without minting a key.
    pub fn has_host(&self) -> bool {
        self.enabled || self.fingerprint.is_some()
    }

    pub fn bind_choice(&self) -> BindChoice {
        BindChoice::of(&self.bind)
    }
}

/// The bind modes as Settings offers them (design §5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindChoice {
    Lan,
    Tailnet,
    All,
    Custom,
}

impl BindChoice {
    pub const EVERY: [BindChoice; 4] = [
        BindChoice::Lan,
        BindChoice::Tailnet,
        BindChoice::All,
        BindChoice::Custom,
    ];

    pub fn of(bind: &str) -> BindChoice {
        match bind.parse::<BindMode>() {
            Ok(BindMode::Lan) | Err(_) => BindChoice::Lan,
            Ok(BindMode::Tailnet) => BindChoice::Tailnet,
            Ok(BindMode::All) => BindChoice::All,
            Ok(BindMode::Ip(_)) => BindChoice::Custom,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BindChoice::Lan => "Local network",
            BindChoice::Tailnet => "Tailnet",
            BindChoice::All => "All interfaces",
            BindChoice::Custom => "One address",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            BindChoice::Lan => "Devices on your home or office network.",
            BindChoice::Tailnet => {
                "Devices on your Tailscale or WireGuard network. Nobody outside it can reach the port."
            }
            BindChoice::All => "Every network this computer is on, public ones included.",
            BindChoice::Custom => "Only the address you enter.",
        }
    }

    /// The `bind` value to send, `None` for [`BindChoice::Custom`] (the
    /// address comes from the field).
    pub fn wire(self) -> Option<&'static str> {
        match self {
            BindChoice::Lan => Some("lan"),
            BindChoice::Tailnet => Some("tailnet"),
            BindChoice::All => Some("all"),
            BindChoice::Custom => None,
        }
    }
}

/// `BeginPairing`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferTicket {
    pub uri: String,
    /// `XXXX-XXXX-XXXX`.
    pub code: String,
    /// Unix seconds.
    pub expires_at: u64,
}

/// A device waiting for approval (`WatchPairingRequests`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairing {
    pub request_id: String,
    /// `qr` or `code`.
    pub via: String,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub app_version: String,
    pub client_fingerprint: String,
    pub suggested_scopes: Scopes,
    /// The device typed the code, so it couldn't pin this host's key: the
    /// person must compare this host's fingerprint on both screens.
    #[serde(default)]
    pub confirm_fingerprint: bool,
    pub expires_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PairingView {
    pub pending: Option<PendingPairing>,
    pub host_fingerprint: String,
}

/// A `ListPairedDevices` row.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub scopes: Scopes,
    pub created_at: u64,
    #[serde(default)]
    pub last_seen_at: Option<u64>,
    #[serde(default)]
    pub revoked: bool,
    pub fingerprint: String,
    #[serde(default)]
    pub connections: usize,
    /// How it joined: `paired` (a QR code or typed code) or `account` (the
    /// Halterio account introduced it, one-connection-model.md §3).
    #[serde(default = "paired_origin")]
    pub origin: String,
    /// An account device's kind: `computer`, `phone` or `cloud`.
    #[serde(default)]
    pub kind: Option<String>,
}

fn paired_origin() -> String {
    "paired".into()
}

impl PairedDevice {
    /// The Halterio account introduced it: revoking it here removes it from
    /// the account too.
    pub fn from_account(&self) -> bool {
        self.origin == "account"
    }

    /// How it joined, for its row.
    pub fn origin_label(&self) -> &'static str {
        if self.from_account() {
            "Signed in to Halterio"
        } else {
            "Paired with a code"
        }
    }
}

/// A `WatchRemotePresence` row: an unrevoked paired device, connected ones
/// first, then by last seen.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Presence {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub connections: usize,
    #[serde(default)]
    pub last_seen_at: Option<u64>,
}

pub use halterio_remote::AuditEntry;

/// A `ListRemoteHosts` / `WatchRemoteHosts` row: a computer this one paired
/// with (RC3).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHost {
    pub id: String,
    pub name: String,
    pub fingerprint: String,
    #[serde(default)]
    pub addresses: Vec<String>,
    pub scopes: Scopes,
    /// `connecting`, `connected`, `offline`, `refused` or `revoked`.
    pub state: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub last_connected_at: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

/// How a paired computer's row describes its connection.
pub fn host_state_label(host: &RemoteHost, now: u64) -> String {
    match host.state.as_str() {
        "connected" => match &host.address {
            Some(address) => format!("Connected via {address}"),
            None => "Connected".into(),
        },
        "connecting" => "Connecting\u{2026}".into(),
        "revoked" => "Removed this computer".into(),
        "refused" => "Refused the connection".into(),
        _ => match host.last_connected_at {
            Some(_) => format!(
                "Offline \u{b7} {}",
                last_seen_label(host.last_connected_at, now).replace("Last seen", "last connected")
            ),
            None => "Offline".into(),
        },
    }
}

/// Spec defaults for a device's platform (design §5.3): a phone gets
/// observe, drive and review; a computer also gets workspace.
pub fn default_scopes(platform: &str) -> Scopes {
    halterio_remote::pairing::default_scopes(platform)
}

/// Shells and device configuration: always opt-in, marked in the UI.
pub fn is_powerful(scope: Scope) -> bool {
    matches!(scope, Scope::Terminal | Scope::Admin)
}

/// Never pre-checked on the approval sheet: the powerful scopes, and
/// `cloud`, which the person's cloud provider bills for (remote-control.md
/// §5.3a).
pub fn is_opt_in(scope: Scope) -> bool {
    is_powerful(scope) || scope == Scope::Cloud
}

/// The badge beside a scope on the approval sheet and a device's access.
pub fn scope_badge(scope: Scope) -> Option<&'static str> {
    if is_powerful(scope) {
        Some("Powerful")
    } else if scope == Scope::Cloud {
        Some("Your provider bills you")
    } else {
        None
    }
}

pub fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Observe => "Observe",
        Scope::Drive => "Drive",
        Scope::Review => "Review",
        Scope::Workspace => "Workspace",
        Scope::Terminal => "Terminal",
        Scope::Admin => "Admin",
        Scope::Cloud => "Cloud",
    }
}

pub fn scope_description(scope: Scope) -> &'static str {
    match scope {
        Scope::Observe => "See sessions, transcripts and status.",
        Scope::Drive => "Start agents, send messages and stop runs.",
        Scope::Review => "Read code changes and comment on pull requests.",
        Scope::Workspace => "Read and change files, branches and worktrees.",
        Scope::Terminal => "Open shells and type in them.",
        Scope::Admin => "Change providers, logins, updates and settings.",
        Scope::Cloud => {
            "Start Cloud sessions and start and stop Cloud computers. Your cloud provider bills you for them."
        }
    }
}

/// `scopes` with `scope` switched on or off.
pub fn toggle_scope(scopes: Scopes, scope: Scope) -> Scopes {
    if scopes.contains(scope) {
        scopes.iter().filter(|s| *s != scope).collect()
    } else {
        scopes.with(scope)
    }
}

/// "observe, drive, review".
pub fn scopes_summary(scopes: Scopes) -> String {
    if scopes.is_empty() {
        return "No access".into();
    }
    scopes
        .iter()
        .map(Scope::name)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn is_phone(platform: &str) -> bool {
    matches!(platform, "ios" | "ipados" | "android")
}

pub fn platform_icon(platform: &str) -> &'static str {
    if is_phone(platform) {
        crate::icons::SMARTPHONE
    } else {
        crate::icons::LAPTOP
    }
}

pub fn platform_label(platform: &str) -> &str {
    match platform {
        "ipados" => "iPadOS",
        other => crate::settings::devices::platform_label(other),
    }
}

/// Unix seconds now.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `m:ss` left until `expires_at`, `None` once it has passed.
pub fn countdown(expires_at: u64, now: u64) -> Option<String> {
    let left = expires_at.checked_sub(now).filter(|left| *left > 0)?;
    Some(format!("{}:{:02}", left / 60, left % 60))
}

/// "just now" / "5m ago" / "never".
pub fn last_seen_label(last_seen_at: Option<u64>, now: u64) -> String {
    let Some(at) = last_seen_at else {
        return "Never connected".into();
    };
    let at = chrono::DateTime::from_timestamp(at as i64, 0);
    let now = chrono::DateTime::from_timestamp(now as i64, 0).unwrap_or_else(chrono::Utc::now);
    format!(
        "Last seen {}",
        crate::settings::devices::format_last_seen(at, now)
    )
}

/// The remote-access status and paired-device presence behind the settings
/// page. One per window's shell.
pub struct RemoteAccess {
    state: Entity<AppState>,
    engine: Option<EngineHandle>,
    status: Option<Status>,
    presence: Vec<Presence>,
    status_task: Option<Task<()>>,
    presence_task: Option<Task<()>>,
    /// The account lock as the engine sees it (P5), once it answered.
    lock: Option<crate::account_lock::LockStatus>,
    /// A recovery code just made, until the person says they saved it.
    recovery_code: Option<String>,
    lock_task: Option<Task<()>>,
    enable_task: Option<Task<()>>,
    /// Looks at Cloud computer requests again after their grace
    /// ([`crate::account_lock::CLOUD_GRACE_MS`]).
    recheck_task: Option<Task<()>>,
    _observe: Option<Subscription>,
}

impl RemoteAccess {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |this: &mut Self, _, cx| this.sync_engine(cx));
        let mut this = Self {
            state,
            engine: None,
            status: None,
            presence: Vec::new(),
            status_task: None,
            presence_task: None,
            lock: None,
            recovery_code: None,
            lock_task: None,
            enable_task: None,
            recheck_task: None,
            _observe: Some(observe),
        };
        this.sync_engine(cx);
        this
    }

    /// Fixtures and tests: fixed data, no engine.
    pub fn fixture(
        state: Entity<AppState>,
        status: Status,
        presence: Vec<Presence>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            state,
            engine: None,
            status: Some(status),
            presence,
            status_task: None,
            presence_task: None,
            lock: None,
            recovery_code: None,
            lock_task: None,
            enable_task: None,
            recheck_task: None,
            _observe: None,
        }
    }

    /// The account lock, once the engine answered.
    pub fn lock(&self) -> Option<&crate::account_lock::LockStatus> {
        self.lock.as_ref()
    }

    /// A recovery code to show once.
    pub fn recovery_code(&self) -> Option<&str> {
        self.recovery_code.as_deref()
    }

    pub fn set_recovery_code(&mut self, code: Option<String>, cx: &mut Context<Self>) {
        self.recovery_code = code;
        cx.notify();
    }

    /// Fixtures and tests: a lock status with no engine behind it (no toasts).
    pub fn fixture_lock(
        &mut self,
        lock: crate::account_lock::LockStatus,
        recovery_code: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.lock = Some(lock);
        self.recovery_code = recovery_code;
        cx.notify();
    }

    /// A newer lock status (from the watch, or after a change).
    pub fn set_lock(&mut self, lock: crate::account_lock::LockStatus, cx: &mut Context<Self>) {
        match crate::account_lock::approval_changed(self.lock.as_ref(), &lock) {
            Some(true) => crate::toast::success(
                cx,
                "This computer is approved. Your other devices can connect to it now.",
            ),
            Some(false) => crate::toast::show_with_action(
                cx,
                crate::toast::ToastKind::Info,
                "This computer needs approval again. Approve it on another of your devices.",
                "Details",
                |window, cx| {
                    crate::waiting_line::open_settings_place(
                        "halterio://settings/remote-access",
                        window,
                        cx,
                    );
                },
            ),
            None => {}
        }
        self.announce_lock(&lock, cx);
        if self.lock.as_ref() != Some(&lock) {
            self.lock = Some(lock);
            cx.notify();
        }
    }

    /// Toasts for the lock: a device asking to join (with Review), this
    /// computer waiting, the one-time prompt; and a new account's lock
    /// turned on, its recovery code kept to show.
    fn announce_lock(&mut self, lock: &crate::account_lock::LockStatus, cx: &mut Context<Self>) {
        use crate::account_lock as al;
        let review = |window: &mut gpui::Window, cx: &mut gpui::App| {
            crate::waiting_line::open_settings_place(
                "halterio://settings/remote-access",
                window,
                cx,
            );
        };
        let found = al::take_new_requests(lock, chrono::Utc::now().timestamp_millis());
        self.recheck_task = found.recheck_in_ms.map(|wait| {
            let wait = std::time::Duration::from_millis(wait.max(0) as u64 + 250);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(lock) = this.lock.clone() {
                        this.announce_lock(&lock, cx);
                    }
                });
            })
        });
        for device in found.toast {
            crate::toast::show_with_action(
                cx,
                crate::toast::ToastKind::Info,
                format!("{}. Code {}.", al::join_title(&device), device.join_code),
                "Review",
                review,
            );
        }
        match al::lock_view(Some(lock)) {
            al::LockView::Waiting { code } if al::first_time(&al::WAIT_TOASTED) => {
                crate::toast::show_with_action(
                    cx,
                    crate::toast::ToastKind::Info,
                    format!("Approve this sign-in on another device. Code {code}."),
                    "Details",
                    review,
                );
            }
            // A new account turns it on by itself only while this is its
            // only device: with others listed, the person sees them first
            // (RC-7), so a key planted before isn't approved unseen.
            al::LockView::Offer { devices }
                if lock.offer.as_deref() == Some("new") && devices.is_empty() =>
            {
                if al::first_time(&al::AUTO_ENABLED) {
                    self.enable_lock_for_new_account(cx);
                }
            }
            al::LockView::Confirm { lock } if al::first_time(&al::CONFIRM_TOASTED) => {
                crate::toast::show_with_action(
                    cx,
                    crate::toast::ToastKind::Info,
                    al::confirm_copy(&lock).0,
                    "Review",
                    review,
                );
            }
            al::LockView::Offer { .. } if al::first_time(&al::OFFER_TOASTED) => {
                crate::toast::show_with_action(
                    cx,
                    crate::toast::ToastKind::Info,
                    "Turn on account lock, so new devices need your approval.",
                    "Review",
                    review,
                );
            }
            _ => {}
        }
    }

    /// A new account: its first device turns the lock on (design §11) and
    /// keeps the recovery code to show once.
    fn enable_lock_for_new_account(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.enable_task = Some(cx.spawn(async move |this, cx| {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Changed {
                status: crate::account_lock::LockStatus,
                recovery_code: Option<String>,
            }
            let changed = engine
                .client()
                .call_as::<Changed>(
                    methods::CHANGE_ACCOUNT_LOCK,
                    serde_json::json!({ "action": "enable" }),
                )
                .await;
            this.update(cx, |this, cx| match changed {
                Ok(changed) => {
                    this.recovery_code = changed.recovery_code;
                    this.set_lock(changed.status, cx);
                    crate::toast::show_with_action(
                        cx,
                        crate::toast::ToastKind::Success,
                        "Account lock is on. Save your recovery code.",
                        "Show",
                        |window, cx| {
                            crate::waiting_line::open_settings_place(
                                "halterio://settings/remote-access",
                                window,
                                cx,
                            );
                        },
                    );
                }
                Err(err) => {
                    let _ = crate::user_error::describe("turn on account lock", err);
                }
            })
            .ok();
        }));
    }

    fn watch_lock(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone().filter(|engine| {
            engine
                .engine_info()
                .supports(halterio_proto::capabilities::ACCOUNT_LOCK_V1)
        }) else {
            return;
        };
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
        self.lock_task = Some(cx.spawn(async move |this, cx| {
            // The engine checked the capability, so the stream exists; if it
            // ends (the engine dropped it), subscribe again rather than leave
            // Settings showing an old state until the app restarts.
            loop {
                if let Ok(mut rx) = engine
                    .client()
                    .subscribe_scoped(methods::WATCH_ACCOUNT_LOCK, serde_json::json!({}))
                    .await
                {
                    while let Some(value) = rx.recv().await {
                        let Ok(lock) =
                            serde_json::from_value::<crate::account_lock::LockStatus>(value)
                        else {
                            tracing::warn!("dropping a malformed account lock frame");
                            continue;
                        };
                        if this.update(cx, |this, cx| this.set_lock(lock, cx)).is_err() {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(RETRY_DELAY).await;
                if this.update(cx, |_, _| ()).is_err() {
                    return;
                }
            }
        }));
    }

    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    pub fn presence(&self) -> &[Presence] {
        &self.presence
    }

    pub fn engine(&self) -> Option<EngineHandle> {
        self.engine.clone()
    }

    /// A newer status from the settings page (after `SetRemoteAccess`).
    pub fn set_status(&mut self, status: Status, cx: &mut Context<Self>) {
        let had_host = self.status.as_ref().is_some_and(Status::has_host);
        let has_host = status.has_host();
        self.status = Some(status);
        if has_host && !had_host {
            self.watch_presence(cx);
        }
        cx.notify();
    }

    /// Fixtures and tests.
    pub fn set_presence(&mut self, presence: Vec<Presence>, cx: &mut Context<Self>) {
        self.apply_presence(presence, cx);
    }

    /// Re-read the status (the settings page opening). Engines from before
    /// Direct Link have none: no status, no pill.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone().filter(|engine| {
            engine
                .engine_info()
                .supports(halterio_proto::capabilities::REMOTE_LINK_V1)
        }) else {
            return;
        };
        self.status_task = Some(cx.spawn(async move |this, cx| {
            let status = engine
                .client()
                .call_as::<Status>(methods::REMOTE_STATUS, serde_json::json!({}))
                .await;
            this.update(cx, |this, cx| match status {
                Ok(status) => this.set_status(status, cx),
                Err(err) => tracing::debug!(error = %err, "remote status unavailable"),
            })
            .ok();
        }));
    }

    fn sync_engine(&mut self, cx: &mut Context<Self>) {
        let engine = self.state.read(cx).engine().cloned();
        let same = match (&engine, &self.engine) {
            (Some(a), Some(b)) => a.same_connection(b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.engine = engine;
        self.status = None;
        self.presence.clear();
        self.presence_task = None;
        self.lock = None;
        self.lock_task = None;
        self.refresh(cx);
        self.watch_lock(cx);
        cx.notify();
    }

    fn watch_presence(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        const RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
        self.presence_task = Some(cx.spawn(async move |this, cx| {
            loop {
                match engine
                    .client()
                    .subscribe_scoped(methods::WATCH_REMOTE_PRESENCE, serde_json::json!({}))
                    .await
                {
                    Ok(mut rx) => {
                        while let Some(value) = rx.recv().await {
                            #[derive(Deserialize)]
                            struct Frame {
                                devices: Vec<Presence>,
                            }
                            let Ok(frame) = serde_json::from_value::<Frame>(value) else {
                                tracing::warn!("dropping malformed remote presence frame");
                                continue;
                            };
                            if this
                                .update(cx, |this, cx| this.apply_presence(frame.devices, cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Err(err) => tracing::debug!(error = %err, "remote presence unavailable"),
                }
                if this.update(cx, |_, _| {}).is_err() {
                    return;
                }
                cx.background_executor().timer(RETRY_DELAY).await;
            }
        }));
    }

    fn apply_presence(&mut self, presence: Vec<Presence>, cx: &mut Context<Self>) {
        // TODO(RC2 follow-up): toast when a paired device connects for the
        // first time from a new address (design §6). Presence carries no peer
        // address yet; it needs `addr` on `Presence` or a connection event
        // from the engine.
        if presence != self.presence {
            self.presence = presence;
            cx.notify();
        }
    }
}

/// The QR modules of `text`, row-major, `None` if it doesn't fit a QR code.
pub fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let qr = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).ok()?;
    let n = qr.size() as usize;
    let mut modules = Vec::with_capacity(n * n);
    for y in 0..n as i32 {
        for x in 0..n as i32 {
            modules.push(qr.get_module(x, y));
        }
    }
    Some((n, modules))
}

/// A QR code of `text`, `side` px square including the 4-module quiet zone,
/// dark modules on a white card so every phone camera reads it in any theme.
pub fn qr_code(text: &str, side: f32) -> AnyElement {
    let Some((n, modules)) = qr_modules(text) else {
        return div().size(px(side)).into_any_element();
    };
    const QUIET: usize = 4;
    let ink: Hsla = gpui::black();
    div()
        .size(px(side))
        .flex_none()
        .rounded(px(10.0))
        .bg(gpui::white())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, _, window, _| {
                    let total = (n + 2 * QUIET) as f32;
                    let scale = window.scale_factor();
                    // Whole device pixels per module keep the edges crisp.
                    let unit = ((f32::from(bounds.size.width) * scale / total).floor() / scale)
                        .max(1.0 / scale);
                    let drawn = unit * n as f32;
                    let x0 = f32::from(bounds.origin.x)
                        + ((f32::from(bounds.size.width) - drawn) / 2.0 * scale).round() / scale;
                    let y0 = f32::from(bounds.origin.y)
                        + ((f32::from(bounds.size.height) - drawn) / 2.0 * scale).round() / scale;
                    for y in 0..n {
                        // Runs of dark modules paint as one quad.
                        let mut x = 0;
                        while x < n {
                            if !modules[y * n + x] {
                                x += 1;
                                continue;
                            }
                            let start = x;
                            while x < n && modules[y * n + x] {
                                x += 1;
                            }
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(x0 + unit * start as f32), px(y0 + unit * y as f32)),
                                    size(px(unit * (x - start) as f32), px(unit)),
                                ),
                                ink,
                            ));
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_defaults_follow_the_spec() {
        let phone: Vec<_> = default_scopes("ios").iter().collect();
        assert_eq!(phone, [Scope::Observe, Scope::Drive, Scope::Review]);
        assert_eq!(default_scopes("android"), default_scopes("ios"));
        let computer: Vec<_> = default_scopes("macos").iter().collect();
        assert_eq!(
            computer,
            [
                Scope::Observe,
                Scope::Drive,
                Scope::Review,
                Scope::Workspace
            ]
        );
        for platform in ["ios", "macos", "linux", "windows"] {
            for scope in [Scope::Terminal, Scope::Admin] {
                assert!(!default_scopes(platform).contains(scope), "{platform}");
                assert!(is_powerful(scope));
            }
        }
        assert!(!is_powerful(Scope::Workspace));
        for platform in ["ios", "android", "macos"] {
            assert!(
                !default_scopes(platform).contains(Scope::Cloud),
                "{platform}"
            );
        }
        assert!(is_opt_in(Scope::Cloud) && !is_powerful(Scope::Cloud));
        assert_eq!(scope_badge(Scope::Cloud), Some("Your provider bills you"));
        assert!(!scope_description(Scope::Cloud).contains("plan"));
        assert_eq!(scope_badge(Scope::Terminal), Some("Powerful"));
        assert_eq!(scope_badge(Scope::Drive), None);
    }

    #[test]
    fn toggling_a_scope_flips_only_that_scope() {
        let scopes = default_scopes("ios");
        let with_terminal = toggle_scope(scopes, Scope::Terminal);
        assert!(with_terminal.contains(Scope::Terminal));
        assert!(with_terminal.contains(Scope::Observe));
        assert_eq!(toggle_scope(with_terminal, Scope::Terminal), scopes);
        assert_eq!(scopes_summary(Scopes::NONE), "No access");
        assert_eq!(scopes_summary(scopes), "observe, drive, review");
    }

    #[test]
    fn countdown_counts_down_and_stops() {
        assert_eq!(countdown(1_300, 1_000).as_deref(), Some("5:00"));
        assert_eq!(countdown(1_300, 1_241).as_deref(), Some("0:59"));
        assert_eq!(countdown(1_300, 1_300), None);
        assert_eq!(countdown(1_300, 2_000), None);
    }

    #[test]
    fn bind_choices_round_trip() {
        assert_eq!(BindChoice::of("lan"), BindChoice::Lan);
        assert_eq!(BindChoice::of("tailnet"), BindChoice::Tailnet);
        assert_eq!(BindChoice::of("all"), BindChoice::All);
        assert_eq!(BindChoice::of("192.168.1.20"), BindChoice::Custom);
        assert_eq!(BindChoice::of("nonsense"), BindChoice::Lan);
        assert_eq!(BindChoice::Custom.wire(), None);
    }

    #[test]
    fn host_rpcs_wait_for_a_key_or_the_listener() {
        assert!(!Status::default().has_host());
        let keyed = Status {
            fingerprint: Some("1a2b-3c4d-5e6f-7a8b".into()),
            ..Status::default()
        };
        assert!(keyed.has_host());
        let on = Status {
            enabled: true,
            ..Status::default()
        };
        assert!(on.has_host());
    }

    #[test]
    fn engine_replies_parse() {
        let status: Status = serde_json::from_value(serde_json::json!({
            "enabled": true, "bind": "lan", "port": 28655, "listening": true,
            "addresses": ["192.168.1.20:28655"], "fingerprint": "1a2b-3c4d-5e6f-7a8b",
        }))
        .unwrap();
        assert!(status.listening && status.error.is_none());
        let view: PairingView = serde_json::from_value(serde_json::json!({
            "pending": {
                "requestId": "pr_1", "via": "code", "name": "iPhone", "platform": "ios",
                "appVersion": "1.0", "clientFingerprint": "aaaa-bbbb-cccc-dddd",
                "suggestedScopes": ["observe", "drive", "review"],
                "confirmFingerprint": true, "expiresAt": 100,
            },
            "hostFingerprint": "1a2b-3c4d-5e6f-7a8b",
        }))
        .unwrap();
        let pending = view.pending.unwrap();
        assert!(pending.confirm_fingerprint);
        assert_eq!(pending.suggested_scopes, default_scopes("ios"));
        let device: PairedDevice = serde_json::from_value(serde_json::json!({
            "id": "rd_1", "name": "iPhone", "platform": "ios",
            "publicKey": "AAAA", "scopes": ["observe"], "createdAt": 1,
            "fingerprint": "aaaa-bbbb-cccc-dddd", "connections": 2,
        }))
        .unwrap();
        assert_eq!(device.connections, 2);
        assert!(!device.revoked);
    }

    #[test]
    fn qr_encodes_an_offer_uri() {
        let (n, modules) = qr_modules(
            "halterio://pair?v=1&d=dev-1&n=Studio&k=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&s=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB&a=192.168.1.20:28655&e=1700000000",
        )
        .unwrap();
        assert!(n >= 21);
        assert_eq!(modules.len(), n * n);
        // The top-left finder pattern's corner is dark.
        assert!(modules[0]);
    }
}
