//! Customizations (docs/customizations.md): what an agent adds to this
//! computer's window, kept in `{data_dir}/customizations/<id>/`.
//!
//! The engine owns their policy: it scans the folder (and watches it, so an
//! agent's save shows at once), says what state each is in, keeps the
//! person's approvals bound to each one's capability digest, runs their
//! services ([`services`]), and answers the RPCs in `methods`' customizations
//! block. The window code itself runs in the app.
//!
//! Who may do what is decided here, by [`halterio_rpc::caller`]:
//! - only this device's app (full-token IPC) allows capabilities, turns a
//!   customization back on, removes one, or calls its service. An agent's MCP
//!   server dials with the agent-scoped token and is refused, whatever it
//!   asks;
//! - anyone local may list, create, read, or turn one off;
//! - Direct Link and the relay never reach these methods: the remote policy
//!   keeps them local, the relay service refuses them ([`refuse_over_relay`]),
//!   and [`Customizations::dispatch`] refuses any other device's call that
//!   gets here anyway (security review 2026-11-26, A-05).

mod fetch;
mod services;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::StreamExt as _;
use halterio_customize::{Capabilities, Checked, MANIFEST_FILE, Manifest, manifest};
use halterio_rpc::{RpcError, RpcReply, methods, parse_params};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::{broadcast, oneshot, watch};

/// Customizations one computer keeps, at most.
const MAX_CUSTOMIZATIONS: usize = 64;
/// The person's decisions, in the data dir: outside the customizations
/// folder agents write in (security audit 2026-12-05, LO-10).
const STATE_FILE: &str = "customization-approvals.json";
/// Where they were kept before, in the customizations folder.
const OLD_STATE_FILE: &str = ".state.json";
/// Where removed folders go.
const REMOVED_DIR: &str = ".removed";
/// Where services keep their stores.
const DATA_DIR: &str = ".data";
/// How long an app has to answer a snapshot request.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(10);

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::LIST_CUSTOMIZATIONS
            | methods::WATCH_CUSTOMIZATIONS
            | methods::READ_CUSTOMIZATION
            | methods::NEW_CUSTOMIZATION
            | methods::DECIDE_CUSTOMIZATION
            | methods::SET_CUSTOMIZATION_OFF
            | methods::REMOVE_CUSTOMIZATION
            | methods::CALL_CUSTOMIZATION_SERVICE
            | methods::REPORT_CUSTOMIZATION_RUNTIME
            | methods::CUSTOMIZATION_STATUS
            | methods::WATCH_CUSTOMIZATION_REQUESTS
            | methods::ANSWER_CUSTOMIZATION_REQUEST
    )
}

/// Why another device can't reach this computer's customizations.
pub const OTHER_DEVICE_REFUSAL: &str =
    "Customizations belong to the computer they run on. Change them in Halterio there.";

/// The account relay's service, without the customizations: they draw in,
/// and read back from, this computer's window only.
pub fn refuse_over_relay(
    inner: std::sync::Arc<dyn halterio_rpc::RpcService>,
) -> std::sync::Arc<dyn halterio_rpc::RpcService> {
    struct NoCustomizations(std::sync::Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for NoCustomizations {
        async fn handle(&self, method: &str, params: Json) -> Result<RpcReply, RpcError> {
            if handles(method) {
                return Err(RpcError::Failed(OTHER_DEVICE_REFUSAL.into()));
            }
            self.0.handle(method, params).await
        }
    }

    std::sync::Arc::new(NoCustomizations(inner))
}

/// The refusal an agent (or another device) gets for the person's calls.
pub const ONLY_THE_PERSON: &str = "Only the person can do that, in Halterio's window \
     (Settings → Customizations). An agent can't allow a customization, turn one back on, or remove one.";

/// The person's decisions, kept in [`STATE_FILE`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    /// By id: the capabilities as allowed or declined, by digest.
    #[serde(default)]
    approvals: BTreeMap<String, Approval>,
    /// By id: turned off, and why.
    #[serde(default)]
    off: BTreeMap<String, Off>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Approval {
    digest: String,
    allow: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Off {
    reason: String,
    /// Set when the app turned it off after it kept failing: an edit to its
    /// files (a new hash) turns it back on, so an agent can fix its work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_at_hash: Option<String>,
}

/// One customization as scanned.
#[derive(Debug, Clone)]
struct Entry {
    id: String,
    dir: PathBuf,
    hash: String,
    /// SHA-256 of its service's source, when it has one: an approval
    /// covers that code (security audit 2026-12-05, LO-5).
    service_source: Option<String>,
    checked: Result<Checked, String>,
}

impl Entry {
    /// What the person allows: its capabilities and, with a service, that
    /// service's code. An edit to the code asks again.
    fn approval_digest(&self, capabilities: &Capabilities) -> String {
        match &self.service_source {
            None => capabilities.digest(),
            Some(source) => {
                let mut hasher = Sha256::new();
                hasher.update(capabilities.digest().as_bytes());
                hasher.update([0]);
                hasher.update(source.as_bytes());
                format!("sha256:{}", hex(&hasher.finalize()))
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// How a customization is doing, as lists show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Running (or ready to).
    On,
    /// Asks for capabilities the person hasn't allowed yet.
    Waiting,
    /// The person said no to these capabilities.
    Declined,
    /// Turned off (by the person, or after it kept failing).
    Off,
    /// Its manifest or files are wrong; `error` says how.
    Broken,
}

#[derive(Clone)]
pub struct Customizations {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    /// [`STATE_FILE`].
    state_path: PathBuf,
    state: Mutex<State>,
    entries: Mutex<Vec<Entry>>,
    list_tx: watch::Sender<Json>,
    /// What the app last reported about each one's window code.
    runtime: Mutex<HashMap<String, Json>>,
    services: services::Services,
    requests_tx: broadcast::Sender<Json>,
    answers: Mutex<HashMap<u64, oneshot::Sender<Result<String, String>>>>,
    next_request: AtomicU64,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Customizations {
    /// `{data_dir}/customizations`, scanned now and watched from here on
    /// (when a Tokio runtime is running).
    pub fn open(data_dir: &Path) -> Self {
        let root = data_dir.join(halterio_customize::DIR_NAME);
        let _ = std::fs::create_dir_all(&root);
        let state_path = data_dir.join(STATE_FILE);
        let state = load_state(&state_path, &root.join(OLD_STATE_FILE));
        let (list_tx, _) = watch::channel(Json::Null);
        let (requests_tx, _) = broadcast::channel(16);
        let this = Self {
            inner: Arc::new(Inner {
                services: services::Services::new(root.join(DATA_DIR)),
                root,
                state_path,
                state: Mutex::new(state),
                entries: Mutex::new(Vec::new()),
                list_tx,
                runtime: Mutex::new(HashMap::new()),
                requests_tx,
                answers: Mutex::new(HashMap::new()),
                next_request: AtomicU64::new(1),
                watcher: Mutex::new(None),
            }),
        };
        this.rescan();
        this.watch();
        this
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Watch the folder: an agent's save is listed (and reloaded in the
    /// window) at once.
    fn watch(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok() {
                let _ = tx.send(());
            }
        });
        let Ok(mut watcher) = watcher else {
            return;
        };
        use notify::Watcher as _;
        if watcher
            .watch(&self.inner.root, notify::RecursiveMode::Recursive)
            .is_err()
        {
            return;
        }
        *lock(&self.inner.watcher) = Some(watcher);
        let weak = Arc::downgrade(&self.inner);
        handle.spawn(async move {
            while rx.recv().await.is_some() {
                // A save is a burst of events: wait for it to settle.
                tokio::time::sleep(Duration::from_millis(150)).await;
                while rx.try_recv().is_ok() {}
                let Some(inner) = weak.upgrade() else { break };
                Customizations { inner }.rescan();
            }
        });
    }

    /// Read every folder again; publish the list if it changed.
    pub fn rescan(&self) {
        let mut entries = Vec::new();
        if let Ok(dirs) = std::fs::read_dir(&self.inner.root) {
            let mut dirs: Vec<_> = dirs.flatten().collect();
            dirs.sort_by_key(|d| d.file_name());
            for dir in dirs {
                let name = dir.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || !dir.path().is_dir() {
                    continue;
                }
                if entries.len() >= MAX_CUSTOMIZATIONS {
                    break;
                }
                entries.push(scan_one(&name, &dir.path()));
            }
        }
        // An edit turns back on what the app turned off for failing.
        {
            let mut state = lock(&self.inner.state);
            let before = state.off.len();
            state.off.retain(|id, off| match &off.failed_at_hash {
                Some(hash) => entries.iter().any(|e| &e.id == id && &e.hash == hash),
                None => true,
            });
            if state.off.len() != before {
                self.save(&state);
            }
        }
        self.inner.services.retire_stale(&entries_by_hash(&entries));
        *lock(&self.inner.entries) = entries;
        self.publish();
    }

    fn save(&self, state: &State) {
        save_state(&self.inner.state_path, state);
    }

    fn publish(&self) {
        let list = self.list_value();
        self.inner.list_tx.send_if_modified(|current| {
            if *current == list {
                false
            } else {
                *current = list;
                true
            }
        });
    }

    fn status_of(&self, entry: &Entry, state: &State) -> (Status, Option<String>) {
        let checked = match &entry.checked {
            Ok(checked) => checked,
            Err(error) => return (Status::Broken, Some(error.clone())),
        };
        if let Some(off) = state.off.get(&entry.id) {
            return (Status::Off, Some(off.reason.clone()));
        }
        if !checked.capabilities.needs_approval() {
            return (Status::On, None);
        }
        let digest = entry.approval_digest(&checked.capabilities);
        match state.approvals.get(&entry.id) {
            Some(a) if a.digest == digest && a.allow => (Status::On, None),
            Some(a) if a.digest == digest => (Status::Declined, None),
            _ => (Status::Waiting, None),
        }
    }

    fn item(&self, entry: &Entry, state: &State) -> Json {
        let (status, error) = self.status_of(entry, state);
        let mut item = json!({
            "id": entry.id,
            "dir": entry.dir.display().to_string(),
            "hash": entry.hash,
            "status": status,
            "error": error,
        });
        if let Ok(checked) = &entry.checked {
            let m = &checked.manifest;
            let caps = &checked.capabilities;
            let digest = entry.approval_digest(caps);
            let approved = state
                .approvals
                .get(&entry.id)
                .filter(|a| a.allow && a.digest == digest)
                .is_some();
            item.as_object_mut().unwrap().extend(
                json!({
                    "name": m.name,
                    "description": m.description,
                    "version": m.version,
                    "api": checked.api,
                    "entry": checked.entry,
                    "capabilities": caps.granted.iter().map(|c| c.name()).collect::<Vec<_>>(),
                    "asks": caps.granted.iter().map(|c| c.describe()).collect::<Vec<_>>(),
                    "commands": caps.commands,
                    "hosts": caps.hosts,
                    "service": caps.service,
                    "digest": digest,
                    "needsApproval": caps.needs_approval(),
                    "approved": approved,
                })
                .as_object()
                .unwrap()
                .clone(),
            );
        }
        item
    }

    fn list_value(&self) -> Json {
        let entries = lock(&self.inner.entries);
        let state = lock(&self.inner.state);
        json!({
            "dir": self.inner.root.display().to_string(),
            "customizations": entries.iter().map(|e| self.item(e, &state)).collect::<Vec<_>>(),
        })
    }

    fn entry(&self, id: &str) -> Option<Entry> {
        lock(&self.inner.entries).iter().find(|e| e.id == id).cloned()
    }

    fn item_of(&self, id: &str) -> Result<Json, RpcError> {
        let entry = self.entry(id).ok_or_else(|| missing(id))?;
        Ok(self.item(&entry, &lock(&self.inner.state)))
    }

    /// The approved, on, checked customization `id`, or why not.
    fn runnable(&self, id: &str) -> Result<(Entry, Checked), (&'static str, String)> {
        let entry = self
            .entry(id)
            .ok_or(("not_found", format!("There's no customization {id}")))?;
        let (status, error) = self.status_of(&entry, &lock(&self.inner.state));
        let checked = match (&entry.checked, status) {
            (Ok(checked), Status::On) => checked.clone(),
            (_, Status::Broken) => return Err(("broken", error.unwrap_or_default())),
            (_, Status::Off) => return Err(("off", format!("{id} is turned off"))),
            (_, Status::Declined) => return Err(("not_approved", format!("The person declined {id}'s capabilities"))),
            _ => return Err(("not_approved", format!("{id} waits for the person to allow it in Halterio"))),
        };
        Ok((entry, checked))
    }

    pub async fn dispatch(&self, method: &str, params: Json) -> Result<RpcReply, RpcError> {
        let params = if params.is_null() { json!({}) } else { params };
        let caller = halterio_rpc::caller();
        if caller.is_remote() {
            return Err(RpcError::Failed(OTHER_DEVICE_REFUSAL.into()));
        }
        let local = caller.is_local();
        match method {
            methods::LIST_CUSTOMIZATIONS => {
                self.rescan();
                RpcReply::value(&self.list_value())
            }
            methods::WATCH_CUSTOMIZATIONS => {
                self.rescan();
                let rx = self.inner.list_tx.subscribe();
                Ok(RpcReply::Stream(
                    tokio_stream_watch(rx).boxed(),
                ))
            }
            methods::READ_CUSTOMIZATION => {
                let p: IdParams = parse_params(params)?;
                let (entry, checked) = self
                    .runnable(&p.id)
                    .map_err(|(_, why)| RpcError::Failed(why))?;
                let source = read_capped(&entry.dir.join(&checked.entry))
                    .map_err(RpcError::Failed)?;
                RpcReply::value(&json!({
                    "id": entry.id, "hash": entry.hash, "entry": checked.entry, "source": source,
                }))
            }
            methods::NEW_CUSTOMIZATION => {
                let p: NewParams = parse_params(params)?;
                RpcReply::value(&self.create(p)?)
            }
            methods::DECIDE_CUSTOMIZATION => {
                let p: DecideParams = parse_params(params)?;
                if p.allow && !local {
                    return Err(RpcError::Failed(ONLY_THE_PERSON.into()));
                }
                let entry = self.entry(&p.id).ok_or_else(|| missing(&p.id))?;
                let checked = entry
                    .checked
                    .as_ref()
                    .map_err(|e| RpcError::Failed(e.clone()))?;
                if entry.approval_digest(&checked.capabilities) != p.digest {
                    return Err(RpcError::Failed(
                        "It changed while you were looking: review it again".into(),
                    ));
                }
                {
                    let mut state = lock(&self.inner.state);
                    state.approvals.insert(
                        p.id.clone(),
                        Approval {
                            digest: p.digest,
                            allow: p.allow,
                        },
                    );
                    self.save(&state);
                }
                self.publish();
                RpcReply::value(&self.item_of(&p.id)?)
            }
            methods::SET_CUSTOMIZATION_OFF => {
                let p: OffParams = parse_params(params)?;
                if !p.off && !local {
                    return Err(RpcError::Failed(ONLY_THE_PERSON.into()));
                }
                let entry = self.entry(&p.id).ok_or_else(|| missing(&p.id))?;
                {
                    let mut state = lock(&self.inner.state);
                    if p.off {
                        let failed = p.failed.unwrap_or(false);
                        state.off.insert(
                            p.id.clone(),
                            Off {
                                reason: p.reason.unwrap_or_else(|| {
                                    if local { "Turned off".into() } else { "Turned off by an agent".into() }
                                }),
                                failed_at_hash: failed.then(|| entry.hash.clone()),
                            },
                        );
                    } else {
                        state.off.remove(&p.id);
                    }
                    self.save(&state);
                }
                if p.off {
                    self.inner.services.stop(&p.id);
                }
                self.publish();
                RpcReply::value(&self.item_of(&p.id)?)
            }
            methods::REMOVE_CUSTOMIZATION => {
                let p: IdParams = parse_params(params)?;
                if !local {
                    return Err(RpcError::Failed(ONLY_THE_PERSON.into()));
                }
                let entry = self.entry(&p.id).ok_or_else(|| missing(&p.id))?;
                self.inner.services.stop(&p.id);
                let removed = self.inner.root.join(REMOVED_DIR);
                let _ = std::fs::create_dir_all(&removed);
                let stamp = crate::now_ms();
                std::fs::rename(&entry.dir, removed.join(format!("{}-{stamp}", p.id)))
                    .map_err(|e| RpcError::Failed(format!("Couldn't remove {}: {e}", p.id)))?;
                let _ = std::fs::remove_file(self.inner.services.store_path(&p.id));
                {
                    let mut state = lock(&self.inner.state);
                    state.approvals.remove(&p.id);
                    state.off.remove(&p.id);
                    self.save(&state);
                }
                lock(&self.inner.runtime).remove(&p.id);
                self.rescan();
                RpcReply::value(&json!({}))
            }
            methods::CALL_CUSTOMIZATION_SERVICE => {
                // The window calls its service; an agent never does
                // (security audit 2026-12-05, LO-5).
                if !local {
                    return Err(RpcError::Failed(
                        "Only Halterio's window calls a customization's service".into(),
                    ));
                }
                let p: CallParams = parse_params(params)?;
                RpcReply::value(&self.call_service(p).await)
            }
            methods::REPORT_CUSTOMIZATION_RUNTIME => {
                if !local {
                    return Err(RpcError::Failed("Only Halterio's window reports how it runs a customization".into()));
                }
                let id = params
                    .get("id")
                    .and_then(Json::as_str)
                    .ok_or_else(|| RpcError::BadParams("id is required".into()))?
                    .to_owned();
                let mut report = params;
                report["at"] = json!(crate::now_ms());
                lock(&self.inner.runtime).insert(id, report);
                RpcReply::value(&json!({}))
            }
            methods::CUSTOMIZATION_STATUS => {
                let p: StatusParams = parse_params(params)?;
                self.rescan();
                let mut item = self.item_of(&p.id)?;
                item["runtime"] = lock(&self.inner.runtime).get(&p.id).cloned().unwrap_or(Json::Null);
                item["serviceStatus"] = self.inner.services.status(&p.id);
                if p.snapshot {
                    item["snapshot"] = match self.snapshot(&p.id).await {
                        Ok(path) => json!({ "path": path }),
                        Err(why) => json!({ "error": why }),
                    };
                }
                RpcReply::value(&item)
            }
            methods::WATCH_CUSTOMIZATION_REQUESTS => {
                if !local {
                    return Err(RpcError::Failed("Only Halterio's window answers these".into()));
                }
                let rx = self.inner.requests_tx.subscribe();
                Ok(RpcReply::Stream(
                    futures::stream::unfold(rx, |mut rx| async move {
                        loop {
                            match rx.recv().await {
                                Ok(item) => return Some((item, rx)),
                                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(broadcast::error::RecvError::Closed) => return None,
                            }
                        }
                    })
                    .boxed(),
                ))
            }
            methods::ANSWER_CUSTOMIZATION_REQUEST => {
                if !local {
                    return Err(RpcError::Failed("Only Halterio's window answers these".into()));
                }
                let p: AnswerParams = parse_params(params)?;
                if let Some(tx) = lock(&self.inner.answers).remove(&p.request_id) {
                    let _ = tx.send(match (p.path, p.error) {
                        (Some(path), _) => Ok(path),
                        (None, Some(error)) => Err(error),
                        (None, None) => Err("The window didn't say".into()),
                    });
                }
                RpcReply::value(&json!({}))
            }
            other => Err(RpcError::Failed(format!("unknown method {other}"))),
        }
    }

    async fn snapshot(&self, id: &str) -> Result<String, String> {
        if self.inner.requests_tx.receiver_count() == 0 {
            return Err("No Halterio window is open on this computer to take a picture of".into());
        }
        let request_id = self.inner.next_request.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.inner.answers).insert(request_id, tx);
        let _ = self.inner.requests_tx.send(json!({
            "requestId": request_id, "kind": "snapshot", "id": id,
        }));
        let answer = tokio::time::timeout(SNAPSHOT_WAIT, rx).await;
        lock(&self.inner.answers).remove(&request_id);
        match answer {
            Ok(Ok(answer)) => answer,
            _ => Err("The window didn't answer in time".into()),
        }
    }

    async fn call_service(&self, p: CallParams) -> Json {
        let refuse = |reason: &str, message: String| json!({ "ok": false, "reason": reason, "message": message });
        let (entry, checked) = match self.runnable(&p.id) {
            Ok(ok) => ok,
            Err((reason, message)) => return refuse(reason, message),
        };
        let Some(service) = checked.capabilities.service.clone() else {
            return refuse("no_service", format!("{} has no service", p.id));
        };
        let source = match read_capped(&entry.dir.join(&service)) {
            Ok(source) => source,
            Err(why) => return refuse("not_loaded", why),
        };
        // Changed since the scan the approval was checked against: it waits
        // for the person again, never runs code they didn't see.
        if entry.service_source.as_deref() != Some(sha256_hex(source.as_bytes()).as_str()) {
            self.rescan();
            return refuse(
                "not_approved",
                format!("{}'s service changed: it waits for the person to allow it again", p.id),
            );
        }
        let timeout = Duration::from_millis(p.timeout_ms.unwrap_or(30_000).clamp(100, 300_000));
        let answer = self
            .inner
            .services
            .call(
                services::Plan {
                    id: entry.id.clone(),
                    hash: entry.hash.clone(),
                    source,
                    capabilities: checked.capabilities.clone(),
                },
                p.method,
                p.args,
                timeout,
            )
            .await;
        match answer {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err((reason, message)) => refuse(reason, message),
        }
    }

    fn create(&self, p: NewParams) -> Result<Json, RpcError> {
        if !manifest::valid_id(&p.id) {
            return Err(RpcError::Failed(format!(
                "\"{}\" can't be an id: use 2 to 40 lowercase letters, digits and dashes",
                p.id
            )));
        }
        let dir = self.inner.root.join(&p.id);
        if dir.exists() {
            return Err(RpcError::Failed(format!(
                "{} exists already: edit the files in {}",
                p.id,
                dir.display()
            )));
        }
        if lock(&self.inner.entries).len() >= MAX_CUSTOMIZATIONS {
            return Err(RpcError::Failed(format!("{MAX_CUSTOMIZATIONS} customizations at most")));
        }
        let mut capabilities = p.capabilities.clone();
        let service = capabilities.iter().any(|c| c == "service")
            || !p.commands.is_empty()
            || !p.hosts.is_empty()
            || capabilities.iter().any(|c| c == "commands" || c == "network");
        if service && !capabilities.iter().any(|c| c == "service") {
            capabilities.push("service".into());
        }
        if !p.commands.is_empty() && !capabilities.iter().any(|c| c == "commands") {
            capabilities.push("commands".into());
        }
        if !p.hosts.is_empty() && !capabilities.iter().any(|c| c == "network") {
            capabilities.push("network".into());
        }
        let manifest = Manifest {
            id: p.id.clone(),
            name: p.name.trim().to_owned(),
            description: p.description.unwrap_or_default(),
            version: "0.1.0".into(),
            // Written for the API this Halterio offers; later ones keep it
            // working (halterio_customize::api).
            api: Some(halterio_customize::api::API_VERSION),
            entry: None,
            service: service.then(|| "service.luau".to_owned()),
            capabilities,
            commands: p.commands,
            network: (!p.hosts.is_empty()).then_some(manifest::Network { hosts: p.hosts }),
        };
        let checked = manifest
            .clone()
            .check()
            .map_err(RpcError::Failed)?;
        std::fs::create_dir_all(&dir).map_err(|e| RpcError::Failed(e.to_string()))?;
        let mut files = vec![MANIFEST_FILE.to_owned(), "init.luau".to_owned()];
        let write = |name: &str, text: String| {
            std::fs::write(dir.join(name), text).map_err(|e| RpcError::Failed(e.to_string()))
        };
        write(
            MANIFEST_FILE,
            serde_json::to_string_pretty(&manifest).unwrap_or_default() + "\n",
        )?;
        write("init.luau", starter_init(&manifest.name, service))?;
        if service {
            write("service.luau", starter_service(&checked.capabilities))?;
            files.push("service.luau".into());
        }
        self.rescan();
        Ok(json!({
            "item": self.item_of(&p.id)?,
            "dir": dir.display().to_string(),
            "files": files,
            "guide": "Edit init.luau (and service.luau) in that folder; Halterio reloads each save. \
                      describe_elements lists the places you can draw into; customization_status \
                      says how it runs. docs/customizations.md is the whole reference.",
        }))
    }
}

fn tokio_stream_watch(rx: watch::Receiver<Json>) -> impl futures::Stream<Item = Json> + Send {
    futures::stream::unfold((rx, true), |(mut rx, first)| async move {
        if !first && rx.changed().await.is_err() {
            return None;
        }
        let value = rx.borrow_and_update().clone();
        Some((value, (rx, false)))
    })
}

fn entries_by_hash(entries: &[Entry]) -> HashMap<String, String> {
    entries.iter().map(|e| (e.id.clone(), e.hash.clone())).collect()
}

fn missing(id: &str) -> RpcError {
    RpcError::Failed(format!("There's no customization {id}"))
}

fn read_capped(path: &Path) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| format!("{} is missing", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a plain file", path.display()));
    }
    if meta.len() > manifest::MAX_FILE_BYTES {
        return Err(format!("{} is over 256 KB", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))
}

/// Read one folder: its manifest, checked, and a hash over the files that
/// run (a change to any of them is a new version).
fn scan_one(name: &str, dir: &Path) -> Entry {
    let checked = (|| -> Result<Checked, String> {
        let bytes = read_capped(&dir.join(MANIFEST_FILE))
            .map_err(|_| format!("{MANIFEST_FILE} is missing or unreadable"))?;
        let checked = Manifest::parse(bytes.as_bytes())?.check()?;
        if checked.manifest.id != name {
            return Err(format!(
                "Its id is \"{}\" but its folder is \"{name}\": they must match",
                checked.manifest.id
            ));
        }
        for file in std::iter::once(&checked.entry).chain(checked.capabilities.service.iter()) {
            halterio_customize::guard::path::join(dir, file)?;
            read_capped(&dir.join(file))?;
        }
        // Replacing or hiding Halterio's own waits for the person too.
        let source = read_capped(&dir.join(&checked.entry))?;
        Ok(checked.with_code(&source))
    })();
    let mut hasher = Sha256::new();
    let mut files = vec![MANIFEST_FILE.to_owned()];
    if let Ok(checked) = &checked {
        files.push(checked.entry.clone());
        files.extend(checked.capabilities.service.clone());
    }
    for file in files {
        hasher.update(file.as_bytes());
        hasher.update([0]);
        hasher.update(std::fs::read(dir.join(&file)).unwrap_or_default());
        hasher.update([0]);
    }
    // Its pictures (`ui.image`), by name, size and time written: a new
    // picture is a new version, without reading every picture on each scan.
    for picture in halterio_customize::pictures::list(dir) {
        hasher.update(picture.name.as_bytes());
        hasher.update([0]);
        hasher.update(picture.bytes.to_le_bytes());
        hasher.update(picture.modified.to_le_bytes());
    }
    let hash: String = hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect();
    let service_source = checked
        .as_ref()
        .ok()
        .and_then(|checked| checked.capabilities.service.as_ref())
        .and_then(|service| read_capped(&dir.join(service)).ok())
        .map(|source| sha256_hex(source.as_bytes()));
    Entry {
        id: name.to_owned(),
        dir: dir.to_path_buf(),
        hash,
        service_source,
        checked,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// The person's decisions from `path`. The first time, from the old file in
/// the customizations folder: only what was turned off, since an agent
/// could write that file. Every approval asks again, as each one's digest
/// now covers its service's code too.
fn load_state(path: &Path, old: &Path) -> State {
    if let Some(state) = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    {
        return state;
    }
    let Some(old_state) = std::fs::read(old)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok())
    else {
        return State::default();
    };
    let state = State {
        approvals: BTreeMap::new(),
        off: old_state.off,
    };
    save_state(path, &state);
    let _ = std::fs::remove_file(old);
    state
}

/// Owner-only, replaced atomically.
fn save_state(path: &Path, state: &State) {
    let Ok(text) = serde_json::to_string_pretty(state) else {
        return;
    };
    if let Err(error) = halterio_rpc::ipc_auth::write_token(path, &text) {
        tracing::warn!(%error, "customizations: couldn't save the person's decisions");
    }
}

fn starter_init(name: &str, service: bool) -> String {
    let name = name.replace(['"', '\\'], "'");
    let call = if service {
        "\n-- Your service answers here (service.luau, run by the engine once allowed).\n\
         local state = { said = nil }\n\
         halterio.call(\"hello\", { name = \"Halterio\" }, function(answer, err)\n\
         \x20 state.said = answer and answer.hello or (\"error: \" .. tostring(err))\n\
         end)\n"
    } else {
        "\nlocal state = { said = nil }\n"
    };
    let place = "halterio.place { at = \"#chat-composer\", after = function(ctx)\n\
         \x20 if not ctx.session then return nil end\n\
         \x20 local where = ctx.session.branch or ctx.session.title or \"\"\n\
         \x20 return ui.text { (state.said or \"NAME\") .. \" - \" .. where, size = \"sm\", color = \"muted\" }\n\
         end }\n";
    format!(
        "-- {name}: views placed in Halterio's window.\n\
         -- describe_elements lists the places (selectors) and what `ctx` holds in each.\n\
         -- Build nodes with ui.* (the same nodes as show_visual); return nil to draw nothing.\n\
         {call}\n{}",
        place.replace("NAME", &name)
    )
}

fn starter_service(capabilities: &Capabilities) -> String {
    let run = match capabilities.commands.first() {
        Some(program) => format!(
            "\n-- Programs run by name, with no shell: halterio.run(\"{program}\", {{ \"--version\" }})\n"
        ),
        None => String::new(),
    };
    format!(
        "-- The headless half: the engine runs it once the person allows it.\n\
         -- Each call has 2 s of Lua work; waiting on a program or a request is free.\n\
         {run}\n\
         halterio.serve(\"hello\", function(args)\n\
         \x20 return {{ hello = \"hello, \" .. tostring(args.name or \"world\") }}\n\
         end)\n"
    )
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewParams {
    id: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default)]
    hosts: Vec<String>,
}

#[derive(Deserialize)]
struct DecideParams {
    id: String,
    digest: String,
    allow: bool,
}

#[derive(Deserialize)]
struct OffParams {
    id: String,
    off: bool,
    #[serde(default)]
    reason: Option<String>,
    /// The app turned it off because it kept failing.
    #[serde(default)]
    failed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallParams {
    id: String,
    method: String,
    #[serde(default)]
    args: Json,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
struct StatusParams {
    id: String,
    #[serde(default)]
    snapshot: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerParams {
    request_id: u64,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    error: Option<String>,
}
