//! Direct Link host for this engine (docs/design/remote-control.md §3, §5):
//! the `remote-access` settings, the listener's lifecycle, and the §5.2 RPCs.
//!
//! Off by default. When on, paired devices reach the engine's RPC surface
//! through `halterio_remote::RemoteHost`, which filters every call by the
//! device's scopes. Every method here is local only: refused over the device
//! relay ([`refuse_over_relay`]), never forwarded, and denied over Direct Link
//! by the policy table.

use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt;
use halterio_remote::{Advert, Advertiser, BindMode, Identity, Listener, RemoteHost, Scopes};
use halterio_rpc::{RpcError, RpcReply, RpcService, methods, parse_params};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// `{data_dir}/remote/settings.json`.
const SETTINGS_FILE: &str = "settings.json";

/// The `remote-access` settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub enabled: bool,
    pub bind: BindMode,
    pub port: u16,
    /// "Allow older Halterio apps": unsigned command and queue rows run here
    /// (docs/design/one-connection-model.md §5.2), and the relay's plaintext
    /// frames are served and sent (`crate::older_apps`). Off unless the
    /// person turns it on (§8 P6). Its name in the file isn't the one from
    /// before P6 (`allowOlderApps`, on by default and written with any other
    /// setting), so every install starts with it off.
    #[serde(rename = "olderAppsAllowed")]
    pub allow_older_apps: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: BindMode::Lan,
            port: halterio_remote::listener::DEFAULT_PORT,
            allow_older_apps: false,
        }
    }
}

impl Settings {
    /// The settings before the person chose any: off, and bound to the
    /// tailnet when this machine is on one. A tailnet already needs a login
    /// and its ACLs to reach the port, so pairing becomes a second lock
    /// rather than the only one. Otherwise the local network.
    pub fn default_for(interfaces: &[std::net::IpAddr]) -> Settings {
        let bind = if has_tailnet(interfaces) {
            BindMode::Tailnet
        } else {
            BindMode::Lan
        };
        Settings {
            bind,
            ..Settings::default()
        }
    }
}

fn has_tailnet(interfaces: &[std::net::IpAddr]) -> bool {
    interfaces
        .iter()
        .any(|ip| halterio_remote::listener::is_tailnet(*ip))
}

/// This engine's Direct Link host. Methods take `&self`; share it as an `Arc`.
pub struct RemoteAccess {
    data_dir: PathBuf,
    device_id: String,
    inner: tokio::sync::Mutex<Inner>,
    /// The addresses Direct Link takes connections on, while it listens:
    /// what this engine's account directory entry advertises
    /// (`account_devices.rs`).
    addrs_tx: tokio::sync::watch::Sender<Vec<String>>,
    /// Takes a revoked account device out of the account's directory too.
    directory: std::sync::Mutex<Option<Arc<dyn AccountDirectory>>>,
    /// [`Settings::allow_older_apps`], read by the signed-row check without
    /// the settings lock.
    allow_older_apps: std::sync::atomic::AtomicBool,
    /// [`Self::serve_unverified`].
    unverified: std::sync::atomic::AtomicBool,
    /// The host once open, for the signed-row check's lookups and audit
    /// entries (`crate::signed_rows`).
    opened: std::sync::Mutex<Option<Arc<RemoteHost>>>,
}

/// The account device directory, as Settings → Remote access revokes
/// through it (`account_devices.rs`).
#[async_trait::async_trait]
pub trait AccountDirectory: Send + Sync {
    async fn revoke(&self, device_id: &str) -> Result<(), String>;
    /// The account lock as this computer sees it (P5).
    async fn lock_status(&self) -> crate::account_devices::lock::LockStatus;
    fn watch_lock(&self) -> tokio::sync::watch::Receiver<crate::account_devices::lock::LockStatus>;
    async fn lock_change(
        &self,
        change: crate::account_devices::lock::LockChange,
    ) -> Result<crate::account_devices::lock::LockChanged, String>;
    /// Sign-out: take this computer's own entry off the account, signed.
    async fn revoke_self(&self);
    /// This computer paired Cloud computer `device_id` with `host_key`:
    /// approve its directory entry if it's pending with that key.
    async fn approve_cloud(&self, device_id: &str, host_key: &[u8; 32]);
}

#[derive(Default)]
struct Inner {
    settings: Settings,
    /// What paired devices are served; set by [`RemoteAccess::attach`].
    service: Option<Arc<dyn RpcService>>,
    /// The devices their calls may also name ([`halterio_remote::Relay`]).
    relay: Option<halterio_remote::Relay>,
    /// What paired devices holding `cloud` are served instead of `service`
    /// (docs/design/remote-control.md §5.3a).
    cloud_service: Option<Arc<dyn RpcService>>,
    host: Option<Arc<RemoteHost>>,
    listener: Option<Listener>,
    /// The mDNS advertisement while listening on a local network (RC3b).
    advertiser: Option<Advertiser>,
    /// Why the listener isn't running although enabled.
    error: Option<String>,
    /// The account directory as last read (without this engine's entry),
    /// applied to the host when it opens.
    account: Option<Vec<halterio_remote::AccountEntry>>,
    /// A Cloud computer's: code pairings follow the directory's revocations
    /// ([`RemoteAccess::set_pairings_follow_directory`]).
    follow_directory: bool,
    /// The account lock's say on code pairings, while it's on
    /// ([`RemoteAccess::set_lock_guard`]).
    lock_guard: Option<halterio_remote::LockGuard>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    enabled: bool,
    bind: BindMode,
    port: u16,
    listening: bool,
    addresses: Vec<String>,
    /// The host key's fingerprint, once it has one.
    fingerprint: Option<String>,
    /// This machine is on a tailnet, so `tailnet` is a choice that works.
    tailnet: bool,
    /// Listening and advertised on the local network (mDNS), so computers
    /// there find it without its address.
    advertised: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// [`Settings::allow_older_apps`].
    allow_older_apps: bool,
}

impl RemoteAccess {
    /// Read the settings under `data_dir` (the engine's device root). Nothing
    /// listens until [`RemoteAccess::attach`].
    pub fn new(data_dir: &std::path::Path, device_id: &str) -> Arc<RemoteAccess> {
        Self::with_interfaces(
            data_dir,
            device_id,
            &halterio_remote::listener::local_interfaces(),
        )
    }

    /// [`RemoteAccess::new`], with `interfaces` as this machine's addresses
    /// for the default settings.
    fn with_interfaces(
        data_dir: &std::path::Path,
        device_id: &str,
        interfaces: &[std::net::IpAddr],
    ) -> Arc<RemoteAccess> {
        let settings = load_settings(data_dir, interfaces);
        Arc::new(RemoteAccess {
            allow_older_apps: std::sync::atomic::AtomicBool::new(settings.allow_older_apps),
            unverified: std::sync::atomic::AtomicBool::new(false),
            opened: std::sync::Mutex::new(None),
            data_dir: data_dir.to_path_buf(),
            device_id: device_id.to_string(),
            inner: tokio::sync::Mutex::new(Inner {
                settings,
                ..Inner::default()
            }),
            addrs_tx: tokio::sync::watch::channel(Vec::new()).0,
            directory: std::sync::Mutex::new(None),
        })
    }

    /// The engine's device root, where `remote/` lives.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// "Allow older Halterio apps" (Settings → Remote access): unsigned rows
    /// run here (`crate::signed_rows`), and the relay's plaintext frames are
    /// served and sent (`crate::older_apps`).
    pub fn allow_older_apps(&self) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        self.allow_older_apps.load(Acquire) || self.unverified.load(Acquire)
    }

    /// This engine is a Cloud session's machine: it mirrors no account
    /// directory, so it can check nobody's key or seal, and takes its
    /// account's devices as an older app would.
    pub fn serve_unverified(&self) {
        self.unverified
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// The paired device `id` (account or QR, revoked or not): from the
    /// open host, else from the store on disk.
    pub fn paired_device(&self, id: &str) -> Option<halterio_remote::PairedDevice> {
        let host = self
            .opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match host {
            Some(host) => host.device(id),
            None => halterio_remote::PairedDevices::load(&self.data_dir)
                .ok()?
                .get(id)
                .cloned(),
        }
    }

    /// Add `entry` to the audit log (`ListRemoteAudit`): the open host's, or
    /// the file it loads when it opens (remote access may be off).
    pub fn record_audit(&self, entry: halterio_remote::AuditEntry) {
        let host = self
            .opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match host {
            Some(host) => host.audit().record(entry),
            None => halterio_remote::Audit::load(&self.data_dir).record(entry),
        }
    }

    /// The addresses this engine takes Direct Link connections on; empty
    /// while it doesn't listen.
    pub fn watch_addresses(&self) -> tokio::sync::watch::Receiver<Vec<String>> {
        self.addrs_tx.subscribe()
    }

    pub fn set_directory(&self, directory: Arc<dyn AccountDirectory>) {
        *self
            .directory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(directory);
    }

    /// Drop the directory at shutdown: it holds this host back, and the
    /// cycle would keep the engine graph alive after the engine stops.
    pub fn clear_directory(&self) {
        self.directory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    /// Mirror the account device directory (`entries`, without this engine's
    /// own entry) into the paired devices: account devices resume Direct Link
    /// with their own keys and their kind's default scopes, and one that
    /// leaves the directory loses its live sessions
    /// (docs/design/one-connection-model.md §3).
    pub async fn set_account_devices(
        &self,
        entries: Vec<halterio_remote::AccountEntry>,
    ) -> Result<halterio_remote::AccountSync, RpcError> {
        let mut inner = self.inner.lock().await;
        inner.account = Some(entries.clone());
        // Before the engine attached its service there is no host yet; it
        // applies the list when it opens.
        if inner.service.is_none() {
            return Ok(halterio_remote::AccountSync::default());
        }
        let host = self.host(&mut inner)?;
        host.sync_account_devices(&entries).map_err(failed)
    }

    /// On a Cloud computer, a device paired with a code (the desktop that
    /// made it, a phone paired before the directory) loses its pairing when
    /// the account directory revokes its key: every pairing there was made
    /// through the account (D-05).
    pub async fn set_pairings_follow_directory(&self, follow: bool) {
        let mut inner = self.inner.lock().await;
        inner.follow_directory = follow;
        if let Some(host) = &inner.host {
            host.set_pairings_follow_directory(follow);
        }
    }

    /// The account lock this engine pinned, while it's on (EC-1): a code
    /// pairing of a key it holds back is refused, and on a Cloud computer
    /// so is any key it doesn't approve, and earlier pairings of held-back
    /// keys end. `None` while the lock is off.
    pub async fn set_lock_guard(&self, guard: Option<halterio_remote::LockGuard>) {
        let mut inner = self.inner.lock().await;
        if inner.lock_guard == guard {
            return;
        }
        inner.lock_guard = guard.clone();
        if let Some(host) = &inner.host
            && let Err(err) = host.set_lock_guard(guard)
        {
            tracing::warn!(error = %err, "remote: revoking pairings the account lock holds back failed to save");
        }
    }

    /// The lock guard pairings follow now (`None` while the lock is off).
    pub async fn lock_guard(&self) -> Option<halterio_remote::LockGuard> {
        self.inner.lock().await.lock_guard.clone()
    }

    /// [`Self::set_lock_guard`] at engine start, from the pin and directory
    /// copy saved last time (F3-9), so pairings follow the lock before the
    /// first directory read. Never replaces a guard a read already set.
    pub fn preset_lock_guard(&self, guard: Option<halterio_remote::LockGuard>) {
        let Ok(mut inner) = self.inner.try_lock() else {
            tracing::warn!("remote: the account lock guard waits for the first directory read");
            return;
        };
        if inner.lock_guard.is_some() || guard.is_none() {
            return;
        }
        inner.lock_guard = guard.clone();
        if let Some(host) = &inner.host
            && let Err(err) = host.set_lock_guard(guard)
        {
            tracing::warn!(error = %err, "remote: revoking pairings the account lock holds back failed to save");
        }
    }

    /// Give the host the service to serve paired devices, and start the
    /// listener when the settings say so.
    pub async fn attach(&self, service: Arc<dyn RpcService>) {
        self.attach_relaying(service, None, None).await;
    }

    /// [`Self::attach`], where paired devices may also reach the devices
    /// `relay` accepts through this one (docs/design/wsl.md §2.9), and those
    /// holding `cloud` are served `cloud_service` (remote-control.md §5.3a).
    pub async fn attach_relaying(
        &self,
        service: Arc<dyn RpcService>,
        cloud_service: Option<Arc<dyn RpcService>>,
        relay: Option<halterio_remote::Relay>,
    ) {
        let mut inner = self.inner.lock().await;
        inner.service = Some(service);
        inner.cloud_service = cloud_service;
        inner.relay = relay;
        if inner.settings.enabled {
            self.start(&mut inner).await;
        }
    }

    /// Serve one conn of the account relay's `dl` frames: Direct Link through
    /// the relay (docs/design/one-connection-model.md §5.1), whether or not
    /// remote access (the listener) is on. Only devices in the paired store,
    /// account or QR, get in. Before the engine attached its service the
    /// conn is closed, and the client falls back to plaintext frames.
    pub async fn serve_relayed(&self, frames: halterio_rpc::DlFrames) {
        let host = {
            let mut inner = self.inner.lock().await;
            if inner.service.is_none() {
                return;
            }
            match self.host(&mut inner) {
                Ok(host) => host,
                Err(err) => {
                    tracing::warn!(error = %err, "remote: no host for a relayed connection");
                    return;
                }
            }
        };
        host.serve_frames(frames).await;
    }

    /// Close every Direct Link session that came through the relay (this
    /// computer signed out). The listener's stay.
    pub async fn disconnect_relayed(&self) {
        if let Some(host) = &self.inner.lock().await.host {
            host.disconnect_relayed();
        }
    }

    /// Stop listening and close every Direct Link connection.
    pub async fn stop(&self) {
        let mut inner = self.inner.lock().await;
        stop(&mut inner).await;
        self.addrs_tx.send_replace(Vec::new());
    }

    fn host(&self, inner: &mut Inner) -> Result<Arc<RemoteHost>, RpcError> {
        if let Some(host) = &inner.host {
            return Ok(host.clone());
        }
        let service = inner.service.clone().ok_or_else(|| {
            RpcError::Failed("remote access isn't available in this engine".into())
        })?;
        let host = RemoteHost::open(
            &self.data_dir,
            &self.device_id,
            crate::local_device_name(&self.device_id),
            service,
        )
        .map_err(failed)?;
        host.set_relay(inner.relay.clone());
        host.set_cloud_service(inner.cloud_service.clone());
        host.set_pairings_follow_directory(inner.follow_directory);
        if let Err(err) = host.set_lock_guard(inner.lock_guard.clone()) {
            tracing::warn!(error = %err, "remote: revoking pairings the account lock holds back failed to save");
        }
        if let Some(entries) = &inner.account
            && let Err(err) = host.sync_account_devices(entries)
        {
            tracing::warn!(error = %err, "remote: account devices couldn't be saved");
        }
        inner.host = Some(host.clone());
        *self
            .opened
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(host.clone());
        Ok(host)
    }

    async fn start(&self, inner: &mut Inner) {
        stop(inner).await;
        let host = match self.host(inner) {
            Ok(host) => host,
            Err(err) => {
                inner.error = Some(err.to_string());
                return;
            }
        };
        let Settings { bind, port, .. } = inner.settings;
        match Listener::start(host.clone(), bind, port).await {
            Ok(listener) => {
                inner.advertiser = advertise(&host, &self.device_id, &listener);
                self.addrs_tx.send_replace(listener.advertised());
                inner.listener = Some(listener);
                inner.error = None;
            }
            Err(err) => {
                tracing::warn!(%bind, port, error = %err, "remote: listener failed to start");
                inner.error = Some(err.to_string());
            }
        }
    }

    fn status(&self, inner: &Inner) -> Status {
        let fingerprint = match &inner.host {
            Some(host) => Some(host.fingerprint()),
            // Don't mint a key just to show one.
            None => halterio_remote::identity::identity_path(&self.data_dir)
                .exists()
                .then(|| Identity::load_or_create(&self.data_dir).ok())
                .flatten()
                .map(|identity| identity.fingerprint()),
        };
        Status {
            enabled: inner.settings.enabled,
            bind: inner.settings.bind,
            port: inner
                .listener
                .as_ref()
                .map_or(inner.settings.port, Listener::port),
            listening: inner.listener.is_some(),
            addresses: inner
                .listener
                .as_ref()
                .map(Listener::advertised)
                .unwrap_or_default(),
            fingerprint,
            tailnet: has_tailnet(&halterio_remote::listener::local_interfaces()),
            advertised: inner.advertiser.is_some(),
            error: inner.error.clone(),
            allow_older_apps: inner.settings.allow_older_apps,
        }
    }

    fn account_directory(&self) -> Option<Arc<dyn AccountDirectory>> {
        self.directory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Sign-out: take this computer's own entry off the account (signed), so
    /// every host drops its key. Waits at most a few seconds.
    pub async fn revoke_own_entry(&self) {
        if let Some(directory) = self.account_directory() {
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(5), directory.revoke_self())
                    .await;
        }
    }

    /// This computer paired Cloud computer `device_id`: approve its entry
    /// while account lock is on (design §6, "approved by the device that
    /// created them").
    pub async fn approve_cloud_computer(&self, device_id: &str, host_key: &[u8; 32]) {
        if let Some(directory) = self.account_directory() {
            directory.approve_cloud(device_id, host_key).await;
        }
    }

    /// The account lock methods (P5): they need the directory, not the host.
    async fn dispatch_lock(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        use crate::account_devices::lock::{LockChange, LockStatus};
        let directory = self.account_directory();
        match method {
            methods::ACCOUNT_LOCK_STATUS => match directory {
                Some(d) => RpcReply::value(&d.lock_status().await),
                None => RpcReply::value(&LockStatus::default()),
            },
            methods::WATCH_ACCOUNT_LOCK => match directory {
                Some(d) => Ok(RpcReply::Stream(watch_stream(d.watch_lock()))),
                None => Ok(RpcReply::Stream(
                    futures::stream::once(async { json!(LockStatus::default()) })
                        .chain(futures::stream::pending())
                        .boxed(),
                )),
            },
            _ => {
                let change: LockChange = parse_params(params)?;
                let directory = directory.ok_or_else(|| {
                    RpcError::Failed("sign in to Halterio to use account lock".into())
                })?;
                let changed = directory
                    .lock_change(change)
                    .await
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&changed)
            }
        }
    }

    /// Answer one of the §5.2 methods.
    pub async fn dispatch(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if matches!(
            method,
            methods::ACCOUNT_LOCK_STATUS
                | methods::WATCH_ACCOUNT_LOCK
                | methods::CHANGE_ACCOUNT_LOCK
        ) {
            return self.dispatch_lock(method, params).await;
        }
        let mut inner = self.inner.lock().await;
        match method {
            methods::REMOTE_STATUS => RpcReply::value(&self.status(&inner)),
            methods::SET_REMOTE_ACCESS => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    enabled: bool,
                    bind: Option<BindMode>,
                    port: Option<u16>,
                    #[serde(default)]
                    confirm_all: bool,
                }
                let p: P = parse_params(params)?;
                let mut settings = inner.settings;
                settings.enabled = p.enabled;
                settings.bind = p.bind.unwrap_or(settings.bind);
                settings.port = p.port.unwrap_or(settings.port);
                if settings.port == 0 {
                    return Err(RpcError::Failed("port must not be 0".into()));
                }
                if settings.bind.is_wildcard()
                    && !inner.settings.bind.is_wildcard()
                    && !p.confirm_all
                {
                    return Err(RpcError::Failed(
                        "binding every interface needs confirmAll: true".into(),
                    ));
                }
                save_settings(&self.data_dir, &settings).map_err(failed)?;
                inner.settings = settings;
                if settings.enabled {
                    self.start(&mut inner).await;
                } else {
                    stop(&mut inner).await;
                    self.addrs_tx.send_replace(Vec::new());
                    inner.error = None;
                }
                RpcReply::value(&self.status(&inner))
            }
            methods::SET_ALLOW_OLDER_APPS => {
                #[derive(Deserialize)]
                struct P {
                    allow: bool,
                }
                let p: P = parse_params(params)?;
                let mut settings = inner.settings;
                settings.allow_older_apps = p.allow;
                save_settings(&self.data_dir, &settings).map_err(failed)?;
                inner.settings = settings;
                self.allow_older_apps
                    .store(p.allow, std::sync::atomic::Ordering::Release);
                tracing::info!(allow = p.allow, "remote: older Halterio apps");
                RpcReply::value(&self.status(&inner))
            }
            methods::BEGIN_PAIRING => {
                let Some(listener) = &inner.listener else {
                    return Err(RpcError::Failed(
                        "turn on remote access before pairing a device".into(),
                    ));
                };
                let addrs = listener.advertised();
                let host = self.host(&mut inner)?;
                RpcReply::value(&host.begin_pairing(addrs).map_err(failed)?)
            }
            methods::CANCEL_PAIRING => {
                if let Some(host) = &inner.host {
                    host.cancel_pairing();
                }
                RpcReply::value(&json!({ "ok": true }))
            }
            methods::WATCH_PAIRING_REQUESTS => {
                let host = self.host(&mut inner)?;
                Ok(RpcReply::Stream(watch_stream(host.watch_pairing())))
            }
            methods::APPROVE_PAIRING => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    request_id: String,
                    scopes: Scopes,
                    /// The person compared the host key on both screens;
                    /// required for a request made with the typed code.
                    #[serde(default)]
                    fingerprint_confirmed: bool,
                }
                let p: P = parse_params(params)?;
                let host = self.host(&mut inner)?;
                let device = host
                    .approve(&p.request_id, p.scopes, p.fingerprint_confirmed)
                    .map_err(|err| match err {
                        // A code callers match on, not text (F3-15).
                        halterio_remote::RemoteError::Pairing(
                            halterio_remote::PairingError::LockRefused,
                        ) => RpcError::Capability(
                            halterio_rpc::capability_errors::ACCOUNT_LOCK_REFUSED.into(),
                        ),
                        err => failed(err),
                    })?;
                RpcReply::value(&json!({ "device": device }))
            }
            methods::REJECT_PAIRING => {
                let p: RequestId = parse_params(params)?;
                let host = self.host(&mut inner)?;
                host.reject(&p.request_id).map_err(failed)?;
                RpcReply::value(&json!({ "ok": true }))
            }
            methods::LIST_PAIRED_DEVICES => {
                let host = self.host(&mut inner)?;
                RpcReply::value(&json!({ "devices": host.devices() }))
            }
            methods::UPDATE_PAIRED_DEVICE => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    device_id: String,
                    name: Option<String>,
                    scopes: Option<Scopes>,
                }
                let p: P = parse_params(params)?;
                let host = self.host(&mut inner)?;
                let device = host
                    .update_device(&p.device_id, p.name.as_deref(), p.scopes)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("no such paired device".into()))?;
                RpcReply::value(&json!({ "device": device }))
            }
            methods::REVOKE_PAIRED_DEVICE => {
                let p: DeviceId = parse_params(params)?;
                let host = self.host(&mut inner)?;
                let account = host.is_account_device(&p.device_id);
                if !host.revoke_device(&p.device_id).map_err(failed)? {
                    return Err(RpcError::Failed("no such paired device".into()));
                }
                drop(inner);
                // An account device leaves the account too, so no other
                // computer keeps trusting it (it's revoked here either way).
                let directory = self
                    .directory
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                if account && let Some(directory) = directory {
                    directory.revoke(&p.device_id).await.map_err(|err| {
                        RpcError::Failed(format!(
                            "it's revoked on this computer, but removing it from your Halterio account failed: {err}"
                        ))
                    })?;
                }
                RpcReply::value(&json!({ "ok": true }))
            }
            methods::WATCH_REMOTE_PRESENCE => {
                let host = self.host(&mut inner)?;
                let devices = watch_stream(host.watch_presence())
                    .map(|devices| json!({ "devices": devices }))
                    .boxed();
                Ok(RpcReply::Stream(devices))
            }
            methods::LIST_REMOTE_AUDIT => {
                #[derive(Deserialize, Default)]
                #[serde(rename_all = "camelCase", default)]
                struct P {
                    device_id: Option<String>,
                }
                let p: P = if params.is_null() {
                    P::default()
                } else {
                    parse_params(params)?
                };
                let host = self.host(&mut inner)?;
                let entries = host.audit().list(p.device_id.as_deref());
                RpcReply::value(&json!({ "entries": entries }))
            }
            _ => Err(RpcError::UnknownMethod(method.to_string())),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestId {
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceId {
    device_id: String,
}

/// Advertise the listener on the local network. A machine without
/// multicast still listens; it just isn't found by name.
fn advertise(host: &RemoteHost, device_id: &str, listener: &Listener) -> Option<Advertiser> {
    let advert = Advert {
        device_id: device_id.to_string(),
        name: crate::local_device_name(device_id),
        fingerprint: host.fingerprint(),
    };
    Advertiser::start(&advert, &listener.advertised_addrs())
        .inspect_err(|err| tracing::warn!(error = %err, "remote: mDNS advertisement failed"))
        .ok()
        .flatten()
}

async fn stop(inner: &mut Inner) {
    if let Some(advertiser) = inner.advertiser.take() {
        // Withdrawing waits briefly for the goodbye packet.
        let _ = tokio::task::spawn_blocking(move || advertiser.stop()).await;
    }
    if let Some(listener) = inner.listener.take() {
        listener.shutdown().await;
        tracing::info!("remote: Direct Link stopped");
    }
    if let Some(host) = &inner.host {
        host.disconnect_all();
    }
}

fn failed(err: halterio_remote::RemoteError) -> RpcError {
    RpcError::Failed(err.to_string())
}

fn watch_stream<T>(
    rx: tokio::sync::watch::Receiver<T>,
) -> futures::stream::BoxStream<'static, serde_json::Value>
where
    T: Serialize + Send + Sync + 'static,
{
    futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
        if emitted {
            rx.changed().await.ok()?;
        }
        let value = serde_json::to_value(&*rx.borrow_and_update()).ok()?;
        Some((value, (rx, true)))
    })
    .boxed()
}

fn settings_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("remote").join(SETTINGS_FILE)
}

/// Missing or unreadable settings are the defaults: remote access off
/// ([`Settings::default_for`]).
fn load_settings(data_dir: &std::path::Path, interfaces: &[std::net::IpAddr]) -> Settings {
    let path = settings_path(data_dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
            tracing::warn!(path = %path.display(), error = %err, "remote: ignoring unreadable settings");
            Settings::default_for(interfaces)
        }),
        Err(_) => Settings::default_for(interfaces),
    }
}

fn save_settings(
    data_dir: &std::path::Path,
    settings: &Settings,
) -> Result<(), halterio_remote::RemoteError> {
    let json = serde_json::to_string_pretty(settings).expect("settings serialize");
    halterio_rpc::ipc_auth::write_token(&settings_path(data_dir), &json)?;
    Ok(())
}

/// Whether `method` is one of these.
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::REMOTE_STATUS
            | methods::SET_REMOTE_ACCESS
            | methods::SET_ALLOW_OLDER_APPS
            | methods::BEGIN_PAIRING
            | methods::CANCEL_PAIRING
            | methods::WATCH_PAIRING_REQUESTS
            | methods::APPROVE_PAIRING
            | methods::REJECT_PAIRING
            | methods::LIST_PAIRED_DEVICES
            | methods::UPDATE_PAIRED_DEVICE
            | methods::REVOKE_PAIRED_DEVICE
            | methods::WATCH_REMOTE_PRESENCE
            | methods::LIST_REMOTE_AUDIT
            | methods::ACCOUNT_LOCK_STATUS
            | methods::WATCH_ACCOUNT_LOCK
            | methods::CHANGE_ACCOUNT_LOCK
    )
}

/// Wrap the service the device-room relay serves: other account devices
/// can't turn this on, pair, manage paired devices, or start WSL hosts.
pub fn refuse_over_relay(inner: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
    struct LocalOnly(Arc<dyn RpcService>);

    #[async_trait::async_trait]
    impl RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            if handles(method)
                || crate::remote_peers::handles(method)
                || crate::wsl::handles(method)
            {
                return Err(RpcError::Failed(
                    "Remote access is only managed on the device itself".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    #[async_trait::async_trait]
    impl RpcService for Nothing {
        async fn handle(&self, method: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            Ok(RpcReply::Value(json!({ "method": method })))
        }
    }

    async fn call(
        remote: &RemoteAccess,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        match remote.dispatch(method, params).await.unwrap() {
            RpcReply::Value(value) => value,
            RpcReply::Stream(mut stream) => stream.next().await.unwrap(),
        }
    }

    #[tokio::test]
    async fn off_by_default_and_no_key_until_needed() {
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteAccess::with_interfaces(dir.path(), "dev-1", &[lan()]);
        remote.attach(Arc::new(Nothing)).await;
        let status = call(&remote, methods::REMOTE_STATUS, json!({})).await;
        assert_eq!(status["enabled"], false);
        assert_eq!(status["listening"], false);
        assert_eq!(status["bind"], "lan");
        assert_eq!(status["port"], 28655);
        assert_eq!(status["fingerprint"], serde_json::Value::Null);
        assert!(!dir.path().join("remote").exists());
        let err = remote
            .dispatch(methods::BEGIN_PAIRING, json!({}))
            .await
            .err()
            .unwrap();
        assert!(err.to_string().contains("turn on remote access"), "{err}");
    }

    /// P6: before it, `allowOlderApps` was on by default and written with
    /// every other setting, so a file saying so isn't the person's choice.
    #[tokio::test]
    async fn older_apps_are_off_until_turned_on_even_with_a_file_from_before() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("remote")).unwrap();
        std::fs::write(
            settings_path(dir.path()),
            r#"{ "enabled": false, "bind": "lan", "port": 28655, "allowOlderApps": true }"#,
        )
        .unwrap();
        let remote = RemoteAccess::new(dir.path(), "dev-1");
        assert!(!remote.allow_older_apps());
        let status = call(
            &remote,
            methods::SET_ALLOW_OLDER_APPS,
            json!({ "allow": true }),
        )
        .await;
        assert_eq!(status["allowOlderApps"], true);
        assert!(RemoteAccess::new(dir.path(), "dev-1").allow_older_apps());
        // A Cloud session's machine has no switch to turn on.
        let machine = RemoteAccess::new(tempfile::tempdir().unwrap().path(), "cloud-1");
        machine.serve_unverified();
        assert!(machine.allow_older_apps());
    }

    #[tokio::test]
    async fn enabling_listens_pairs_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteAccess::new(dir.path(), "dev-1");
        remote.attach(Arc::new(Nothing)).await;
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let status = call(
            &remote,
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true, "bind": "127.0.0.1", "port": port }),
        )
        .await;
        assert_eq!(status["listening"], true, "{status}");
        assert_eq!(status["addresses"], json!([format!("127.0.0.1:{port}")]));
        assert!(status["fingerprint"].is_string());

        let ticket = call(&remote, methods::BEGIN_PAIRING, json!({})).await;
        let offer = halterio_remote::Offer::parse(ticket["uri"].as_str().unwrap()).unwrap();
        assert_eq!(offer.device_id, "dev-1");
        assert_eq!(offer.addrs, [format!("127.0.0.1:{port}")]);
        let view = call(&remote, methods::WATCH_PAIRING_REQUESTS, json!({})).await;
        assert_eq!(view["pending"], serde_json::Value::Null);
        assert_eq!(view["hostFingerprint"], status["fingerprint"]);
        let presence = call(&remote, methods::WATCH_REMOTE_PRESENCE, json!({})).await;
        assert_eq!(presence, json!({ "devices": [] }));

        // The next engine on this data dir starts listening by itself.
        remote.stop().await;
        drop(remote);
        let again = RemoteAccess::new(dir.path(), "dev-1");
        again.attach(Arc::new(Nothing)).await;
        let status = call(&again, methods::REMOTE_STATUS, json!({})).await;
        assert_eq!(status["listening"], true, "{status}");
        // Re-applying restarts on the same port without tripping over itself.
        let status = call(
            &again,
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": true }),
        )
        .await;
        assert_eq!(status["listening"], true, "{status}");

        let status = call(
            &again,
            methods::SET_REMOTE_ACCESS,
            json!({ "enabled": false }),
        )
        .await;
        assert_eq!(status["listening"], false);
        assert_eq!(status["bind"], "127.0.0.1");
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn port_zero_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteAccess::new(dir.path(), "dev-1");
        let err = remote
            .dispatch(
                methods::SET_REMOTE_ACCESS,
                json!({ "enabled": true, "port": 0 }),
            )
            .await
            .err()
            .unwrap();
        assert!(err.to_string().contains("port"), "{err}");
    }

    #[tokio::test]
    async fn binding_everywhere_needs_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteAccess::new(dir.path(), "dev-1");
        // Security review 2026-10-28, R-08: a wildcard IP is `all` too.
        for bind in ["all", "0.0.0.0", "::"] {
            let err = remote
                .dispatch(
                    methods::SET_REMOTE_ACCESS,
                    json!({ "enabled": false, "bind": bind }),
                )
                .await
                .err()
                .unwrap();
            assert!(err.to_string().contains("confirmAll"), "{bind}: {err}");
        }
        assert!(!settings_path(dir.path()).exists());
    }

    fn lan() -> std::net::IpAddr {
        "192.168.1.20".parse().unwrap()
    }

    #[tokio::test]
    async fn the_default_bind_is_the_tailnet_when_there_is_one() {
        let tailnet: std::net::IpAddr = "100.96.31.50".parse().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let remote = RemoteAccess::with_interfaces(dir.path(), "dev-1", &[lan(), tailnet]);
        let status = call(&remote, methods::REMOTE_STATUS, json!({})).await;
        assert_eq!(status["bind"], "tailnet");
        assert_eq!(status["enabled"], false);

        // A choice the person saved wins, tailnet or not.
        save_settings(
            dir.path(),
            &Settings {
                bind: BindMode::Lan,
                ..Settings::default()
            },
        )
        .unwrap();
        let remote = RemoteAccess::with_interfaces(dir.path(), "dev-1", &[lan(), tailnet]);
        let status = call(&remote, methods::REMOTE_STATUS, json!({})).await;
        assert_eq!(status["bind"], "lan");

        assert_eq!(Settings::default_for(&[lan()]).bind, BindMode::Lan);
        assert_eq!(Settings::default_for(&[]).bind, BindMode::Lan);
    }

    #[test]
    fn every_method_here_is_local_only() {
        for method in methods::ALL.iter().copied().filter(|m| handles(m)) {
            assert_eq!(
                halterio_remote::policy::rule(method),
                halterio_remote::Rule::LocalOnly,
                "{method}"
            );
        }
    }
}
