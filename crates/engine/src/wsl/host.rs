//! The distros the user turned on, each kept running and paired by a task of
//! its own (design §2.4–2.6).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use futures::StreamExt;
use halterio_rpc::{RpcError, RpcReply, methods};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::distros::{self, Distro, DistroState};
use super::store::{self, Entry};
use crate::remote_peers::RemotePeers;

/// Where a turned-on distro is in getting connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Off,
    /// Finding the distro's home and putting the engine there.
    Installing,
    /// Starting the engine, or waiting for it to answer.
    Starting,
    Pairing,
    Connected,
    /// Stopped by an error; retrying with backoff.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistroView {
    #[serde(flatten)]
    pub distro: Distro,
    pub enabled: bool,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What `ListWslDistros` and `WatchWslDistros` answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// `wsl.exe` exists on this machine (always false off Windows).
    pub available: bool,
    pub distros: Vec<DistroView>,
    /// Why the list couldn't be read, when WSL is there but `wsl.exe` failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Listing {
    available: bool,
    distros: Vec<Distro>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct Progress {
    status: Status,
    error: Option<String>,
}

struct Supervisor {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    listing: Listing,
    progress: HashMap<String, Progress>,
    supervisors: HashMap<String, Supervisor>,
    edge_url: Option<String>,
    started: bool,
}

pub struct WslHosts {
    data_dir: PathBuf,
    peers: Arc<RemotePeers>,
    state: Mutex<State>,
    overview: watch::Sender<Overview>,
}

impl WslHosts {
    pub fn new(data_dir: &Path, peers: Arc<RemotePeers>) -> Arc<Self> {
        let state = State {
            entries: store::load(data_dir),
            ..State::default()
        };
        Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            peers,
            state: Mutex::new(state),
            overview: watch::channel(Overview::default()).0,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Keep the turned-on distros running and paired. Nothing happens off
    /// Windows or without WSL. `edge_url` is where this version's Linux
    /// engine is downloaded from.
    pub fn start(self: &Arc<Self>, edge_url: &str) {
        {
            let mut state = self.lock();
            if state.started {
                return;
            }
            state.started = true;
            state.edge_url = Some(edge_url.to_owned());
        }
        if distros::wsl_exe().is_none() {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            this.refresh().await;
            let enabled: Vec<String> = this
                .lock()
                .entries
                .iter()
                .filter(|entry| entry.enabled)
                .map(|entry| entry.name.clone())
                .collect();
            for name in enabled {
                this.supervise(&name);
            }
        });
    }

    /// Stop supervising. The distros' engines keep running, so their agents
    /// do too; the next start reconnects.
    pub fn stop(&self) {
        let supervisors: Vec<Supervisor> = {
            let mut state = self.lock();
            state.started = false;
            state.supervisors.drain().map(|(_, s)| s).collect()
        };
        for supervisor in supervisors {
            let _ = supervisor.stop.send(true);
            supervisor.task.abort();
        }
    }

    /// Read the distro list again.
    async fn refresh(&self) {
        let listing = if distros::wsl_exe().is_none() {
            Listing::default()
        } else {
            match distros::list().await {
                Ok(distros) => Listing {
                    available: true,
                    distros,
                    error: None,
                },
                Err(error) => Listing {
                    available: true,
                    distros: Vec::new(),
                    error: Some(error),
                },
            }
        };
        self.lock().listing = listing;
        self.publish();
    }

    fn publish(&self) {
        let overview = {
            let state = self.lock();
            overview(&state.listing, &state.entries, &state.progress)
        };
        self.overview.send_if_modified(|current| {
            let changed = *current != overview;
            *current = overview;
            changed
        });
    }

    fn set_progress(&self, name: &str, status: Status, error: Option<String>) {
        self.lock()
            .progress
            .insert(name.to_owned(), Progress { status, error });
        self.publish();
    }

    fn entry(&self, name: &str) -> Option<Entry> {
        self.lock()
            .entries
            .iter()
            .find(|entry| entry.name == name)
            .cloned()
    }

    /// Change `name`'s saved entry (creating it) and save the file.
    fn update_entry(&self, name: &str, change: impl FnOnce(&mut Entry)) -> Result<Entry, String> {
        let mut state = self.lock();
        let index = match state.entries.iter().position(|entry| entry.name == name) {
            Some(index) => index,
            None => {
                state.entries.push(Entry {
                    name: name.to_owned(),
                    ..Entry::default()
                });
                state.entries.len() - 1
            }
        };
        change(&mut state.entries[index]);
        store::save(&self.data_dir, &state.entries)
            .map_err(|error| format!("couldn't save the WSL settings: {error}"))?;
        Ok(state.entries[index].clone())
    }

    fn supervise(self: &Arc<Self>, name: &str) {
        let (stop, stopped) = watch::channel(false);
        let this = self.clone();
        let owned = name.to_owned();
        let task = tokio::spawn(async move { this.run(owned, stopped).await });
        let previous = self
            .lock()
            .supervisors
            .insert(name.to_owned(), Supervisor { stop, task });
        if let Some(previous) = previous {
            let _ = previous.stop.send(true);
            previous.task.abort();
        }
    }

    /// Keep `name` connected until told to stop, retrying failures with
    /// backoff (1 s doubling to 60 s).
    async fn run(self: Arc<Self>, name: String, mut stopped: watch::Receiver<bool>) {
        let mut backoff = std::time::Duration::from_secs(1);
        loop {
            match self.connect_once(&name, &mut stopped).await {
                Ok(()) => return,
                Err(error) => {
                    tracing::warn!(distro = %name, %error, "wsl: distro engine not connected");
                    self.set_progress(&name, Status::Error, Some(error));
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = stopped.changed() => return,
            }
            backoff = (backoff * 2).min(std::time::Duration::from_secs(60));
        }
    }

    #[cfg(not(windows))]
    async fn connect_once(
        &self,
        _name: &str,
        _stopped: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        Err("WSL is only available on Windows".into())
    }

    /// One attempt: install, start or reuse, pair, then stay until the link
    /// to the engine drops (an error, so `run` restarts it) or a stop.
    #[cfg(windows)]
    async fn connect_once(
        &self,
        name: &str,
        stopped: &mut watch::Receiver<bool>,
    ) -> Result<(), String> {
        use super::launch::{self, Layout};
        use std::time::Duration;

        let version = env!("CARGO_PKG_VERSION");
        self.set_progress(name, Status::Installing, None);
        let probe = launch::run(&launch::probe_args(name), None, Duration::from_secs(120))
            .await
            .map_err(|error| format!("couldn't start {name}: {error}"))?;
        let probe = launch::parse_probe(&probe.stdout)
            .ok_or_else(|| format!("couldn't find the home directory in {name}"))?;
        let layout = Layout::new(&probe.home);
        let edge_url = self.lock().edge_url.clone();
        let engine =
            super::install::ensure(name, &layout, &probe, edge_url.as_deref(), &self.data_dir)
                .await?;

        self.set_progress(name, Status::Starting, None);
        let entry = self.entry(name).ok_or("the distro was turned off")?;
        let mut guest = connect(name, &layout, entry.ipc_port).await.ok();
        // An engine left running by another app version speaks another
        // protocol version: replace it.
        if guest.is_some() && entry.launched_version.as_deref() != Some(version) {
            if let Some(old) = guest.take() {
                let _ = old.call(methods::STOP_ENGINE, json!({})).await;
                let _ = tokio::time::timeout(Duration::from_secs(30), old.closed()).await;
            }
        }
        let guest = match guest {
            Some(guest) => guest,
            None => {
                let log = self.data_dir.join("wsl").join(format!("{name}.log"));
                let args = launch::engine_args(
                    name,
                    &engine,
                    &probe.home,
                    &layout,
                    entry.ipc_port,
                    &probe.linux_path,
                );
                let child = launch::spawn_engine(&args, &log)
                    .map_err(|error| format!("couldn't start the engine in {name}: {error}"))?;
                crate::managed::reap(child);
                self.update_entry(name, |entry| {
                    entry.launched_version = Some(version.to_owned());
                })?;
                wait_for(name, &layout, entry.ipc_port, &log).await?
            }
        };

        let own = halterio_remote::Identity::load_or_create(&self.data_dir)
            .map_err(|error| format!("couldn't read this computer's link key: {error}"))?
            .fingerprint();
        let paired = entry.host_id.as_deref().filter(|id| self.peers.is_host(id));
        let host_id = match paired {
            Some(id) => {
                super::pairing::enable_link(&guest, entry.link_port).await?;
                id.to_owned()
            }
            None => {
                self.set_progress(name, Status::Pairing, None);
                if let Some(stale) = &entry.host_id {
                    let _ = self.peers.remove(stale);
                }
                let id = super::pairing::pair(&guest, &self.peers, &own, entry.link_port).await?;
                self.update_entry(name, |entry| entry.host_id = Some(id.clone()))?;
                id
            }
        };
        // Paired over loopback, the distro can't be reached from another
        // computer: devices paired with this one reach it through it (§2.9).
        // Forgetting the host (turning the distro off) stops that.
        self.peers.set_relayed(&host_id, true);
        self.peers.wake(&host_id);
        self.set_progress(name, Status::Connected, None);

        // A host that refuses this computer's key lost its pairing (its data
        // was reset): pair again after a few refusals in a row.
        let mut refusals = 0;
        loop {
            tokio::select! {
                _ = stopped.changed() => return Ok(()),
                _ = guest.closed() => return Err(format!("the engine in {name} stopped")),
                _ = tokio::time::sleep(Duration::from_secs(5)) => {
                    if host_state(&self.peers, &host_id).await.as_deref() == Some("refused") {
                        refusals += 1;
                    } else {
                        refusals = 0;
                    }
                    if refusals >= 3 {
                        self.update_entry(name, |entry| entry.host_id = None)?;
                        let _ = self.peers.remove(&host_id);
                        return Err(format!("the engine in {name} no longer knows this computer"));
                    }
                }
            }
        }
    }

    async fn set_enabled(self: &Arc<Self>, name: &str, enabled: bool) -> Result<(), String> {
        if !super::paths::valid_distro_name(name) {
            return Err(format!("{name:?} isn't a WSL distro name"));
        }
        if enabled {
            if distros::wsl_exe().is_none() {
                return Err("WSL isn't available on this computer".into());
            }
            let ports = match self.entry(name) {
                Some(entry) if entry.ipc_port != 0 && entry.link_port != 0 => None,
                _ => Some(
                    store::free_ports()
                        .map_err(|error| format!("couldn't find free ports: {error}"))?,
                ),
            };
            self.update_entry(name, |entry| {
                entry.enabled = true;
                if let Some((ipc, link)) = ports {
                    entry.ipc_port = ipc;
                    entry.link_port = link;
                }
            })?;
            self.supervise(name);
        } else {
            let previous = self.entry(name);
            self.update_entry(name, |entry| {
                entry.enabled = false;
                entry.host_id = None;
            })?;
            if let Some(supervisor) = self.lock().supervisors.remove(name) {
                let _ = supervisor.stop.send(true);
                supervisor.task.abort();
            }
            self.lock().progress.remove(name);
            if let Some(previous) = previous {
                self.turn_off(name, &previous).await;
            }
        }
        self.publish();
        Ok(())
    }

    /// Forget the distro's paired host and stop its engine.
    async fn turn_off(&self, name: &str, previous: &Entry) {
        if let Some(id) = &previous.host_id {
            let _ = self.peers.remove(id);
        }
        #[cfg(windows)]
        {
            use super::launch::{self, Layout};
            // A stopped distro has no engine running, and asking would boot it.
            let running = self
                .lock()
                .listing
                .distros
                .iter()
                .any(|distro| distro.name == name && distro.state == DistroState::Running);
            if !running || previous.ipc_port == 0 {
                return;
            }
            let stop = async {
                let probe = launch::run(
                    &launch::probe_args(name),
                    None,
                    std::time::Duration::from_secs(30),
                )
                .await
                .ok()?;
                let layout = Layout::new(&launch::parse_probe(&probe.stdout)?.home);
                let guest = connect(name, &layout, previous.ipc_port).await.ok()?;
                guest.call(methods::STOP_ENGINE, json!({})).await.ok()
            };
            if stop.await.is_none() {
                tracing::info!(distro = %name, "wsl: no engine to stop");
            }
        }
        #[cfg(not(windows))]
        let _ = name;
    }

    /// The paired host of a turned-on, paired distro named `distro` (any
    /// case, as Windows paths are).
    fn connected_host(&self, distro: &str) -> Option<String> {
        let host = self
            .lock()
            .entries
            .iter()
            .find(|entry| entry.enabled && entry.name.eq_ignore_ascii_case(distro))?
            .host_id
            .clone()?;
        self.peers.is_host(&host).then_some(host)
    }

    /// Whether `device_id` is a distro's engine. Its 127.0.0.1 listeners
    /// already answer on Windows' localhost (WSL forwards them; WSL 1 and
    /// mirrored networking share loopback outright), so a sign-in redirect
    /// there needs no tunnel. The preview tunnel couldn't carry one anyway:
    /// it rides WebRTC, and a distro paired over loopback has no signaling.
    pub fn shares_loopback(&self, device_id: &str) -> bool {
        self.lock()
            .entries
            .iter()
            .any(|entry| entry.enabled && entry.host_id.as_deref() == Some(device_id))
    }

    /// A `createSpace` for this device whose folder is in a connected
    /// distro, as one for the distro's device with its Linux path (design
    /// §2.7): the project then runs there, with Linux Git and tools.
    pub fn handoff_space(&self, params: &Value, local_device: &str) -> Option<Value> {
        handoff_space(params, local_device, |distro| self.connected_host(distro))
    }

    /// The folder browser's roots for the connected distros
    /// (`\\wsl.localhost\<distro>`); a folder picked under one is handed off.
    pub fn drive_roots(&self) -> Vec<halterio_proto::DriveEntry> {
        let names: Vec<String> = self
            .lock()
            .entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.name.clone())
            .collect();
        names
            .into_iter()
            .filter(|name| self.connected_host(name).is_some())
            .filter_map(|name| {
                Some(halterio_proto::DriveEntry {
                    path: super::paths::to_unc(&name, "/")?,
                    name: format!("{name} (WSL)"),
                })
            })
            .collect()
    }

    pub async fn dispatch(
        self: &Arc<Self>,
        method: &str,
        params: Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::LIST_WSL_DISTROS => {
                self.refresh().await;
                RpcReply::value(&*self.overview.borrow())
            }
            methods::WATCH_WSL_DISTROS => {
                self.refresh().await;
                let rx = self.overview.subscribe();
                let stream = futures::stream::unfold((rx, false), |(mut rx, emitted)| async move {
                    if emitted {
                        rx.changed().await.ok()?;
                    }
                    let overview = rx.borrow_and_update().clone();
                    Some((serde_json::to_value(overview).ok()?, (rx, true)))
                });
                Ok(RpcReply::Stream(stream.boxed()))
            }
            methods::SET_WSL_DISTRO_ENABLED => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                    enabled: bool,
                }
                let p: P = serde_json::from_value(params)
                    .map_err(|error| RpcError::BadParams(error.to_string()))?;
                self.set_enabled(&p.name, p.enabled)
                    .await
                    .map_err(RpcError::Failed)?;
                self.refresh().await;
                RpcReply::value(&*self.overview.borrow())
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }
}

/// The paired host's link state, as Settings shows it (`connected`,
/// `refused`, …).
#[cfg_attr(not(windows), allow(dead_code))]
async fn host_state(peers: &Arc<RemotePeers>, id: &str) -> Option<String> {
    let Ok(RpcReply::Value(hosts)) = peers.dispatch(methods::LIST_REMOTE_HOSTS, json!({})).await
    else {
        return None;
    };
    hosts["hosts"]
        .as_array()?
        .iter()
        .find(|host| host["id"] == id)?["state"]
        .as_str()
        .map(str::to_owned)
}

/// Dial the distro engine's IPC with the token it published.
#[cfg(windows)]
async fn connect(
    name: &str,
    layout: &super::launch::Layout,
    port: u16,
) -> Result<halterio_rpc::RpcClient, String> {
    use super::launch;
    let token = launch::run(
        &launch::read_token_args(name, layout),
        None,
        std::time::Duration::from_secs(30),
    )
    .await?;
    halterio_rpc::connect_ws(&format!("ws://127.0.0.1:{port}"), Some(token.stdout.trim()))
        .await
        .map_err(|error| error.to_string())
}

/// Wait for a freshly started engine to answer; its log says why when it
/// doesn't.
#[cfg(windows)]
async fn wait_for(
    name: &str,
    layout: &super::launch::Layout,
    port: u16,
    log: &Path,
) -> Result<halterio_rpc::RpcClient, String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match connect(name, layout, port).await {
            Ok(client) => return Ok(client),
            Err(error) if tokio::time::Instant::now() >= deadline => {
                let tail = super::launch::readable(&std::fs::read(log).unwrap_or_default());
                let tail: String = tail
                    .lines()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(if tail.trim().is_empty() {
                    format!("the engine in {name} didn't answer on 127.0.0.1:{port}: {error}")
                } else {
                    format!("the engine in {name} didn't answer on 127.0.0.1:{port}:\n{tail}")
                });
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
}

fn handoff_space(
    params: &Value,
    local_device: &str,
    host_of: impl Fn(&str) -> Option<String>,
) -> Option<Value> {
    if params.get("op")?.as_str()? != "createSpace"
        || params.get("deviceId")?.as_str()? != local_device
    {
        return None;
    }
    let place = super::paths::parse_unc(params.get("path")?.as_str()?)?;
    let host = host_of(&place.distro)?;
    let mut params = params.clone();
    params["deviceId"] = Value::String(host);
    params["path"] = Value::String(place.path);
    Some(params)
}

/// The distros as Settings shows them: every visible listed distro, then
/// turned-on ones that are no longer listed.
fn overview(
    listing: &Listing,
    entries: &[Entry],
    progress: &HashMap<String, Progress>,
) -> Overview {
    let view = |distro: Distro| {
        let entry = entries.iter().find(|entry| entry.name == distro.name);
        let enabled = entry.is_some_and(|entry| entry.enabled);
        let progress = progress.get(&distro.name);
        DistroView {
            enabled,
            status: match progress {
                Some(progress) if enabled => progress.status,
                _ if enabled => Status::Starting,
                _ => Status::Off,
            },
            host_id: entry
                .filter(|entry| entry.enabled)
                .and_then(|entry| entry.host_id.clone()),
            error: progress
                .filter(|_| enabled)
                .and_then(|progress| progress.error.clone()),
            distro,
        }
    };
    let mut distros: Vec<DistroView> = listing
        .distros
        .iter()
        .filter(|distro| !distro.hidden)
        .cloned()
        .map(view)
        .collect();
    if listing.available && listing.error.is_none() {
        for entry in entries.iter().filter(|entry| entry.enabled) {
            if !listing
                .distros
                .iter()
                .any(|distro| distro.name == entry.name)
            {
                let mut missing = view(Distro {
                    name: entry.name.clone(),
                    is_default: false,
                    state: DistroState::Other("Not installed".into()),
                    version: 0,
                    hidden: false,
                });
                missing.status = Status::Error;
                missing.error = Some(format!(
                    "{} isn't installed in WSL anymore. Turn it off to forget it.",
                    entry.name
                ));
                distros.push(missing);
            }
        }
    }
    Overview {
        available: listing.available,
        distros,
        error: listing.error.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(name: &str, hidden: bool) -> Distro {
        Distro {
            name: name.into(),
            is_default: name == "Ubuntu",
            state: DistroState::Running,
            version: 2,
            hidden,
        }
    }

    fn entry(name: &str, enabled: bool, host: Option<&str>) -> Entry {
        Entry {
            name: name.into(),
            enabled,
            ipc_port: 1,
            link_port: 2,
            host_id: host.map(str::to_owned),
            launched_version: None,
        }
    }

    #[test]
    fn the_overview_hides_tool_distros_and_shows_progress_for_turned_on_ones() {
        let listing = Listing {
            available: true,
            distros: vec![
                distro("Ubuntu", false),
                distro("Debian", false),
                distro("docker-desktop", true),
            ],
            error: None,
        };
        let entries = [
            entry("Ubuntu", true, Some("dev-u")),
            entry("Debian", false, Some("dev-d")),
        ];
        let progress = HashMap::from([
            (
                "Ubuntu".to_owned(),
                Progress {
                    status: Status::Connected,
                    error: None,
                },
            ),
            (
                "Debian".to_owned(),
                Progress {
                    status: Status::Error,
                    error: Some("stale".into()),
                },
            ),
        ]);
        let overview = overview(&listing, &entries, &progress);
        assert!(overview.available);
        let names: Vec<_> = overview
            .distros
            .iter()
            .map(|view| view.distro.name.as_str())
            .collect();
        assert_eq!(names, ["Ubuntu", "Debian"]);
        assert_eq!(overview.distros[0].status, Status::Connected);
        assert_eq!(overview.distros[0].host_id.as_deref(), Some("dev-u"));
        // Off: no stale progress, error or host.
        assert_eq!(overview.distros[1].status, Status::Off);
        assert_eq!(overview.distros[1].error, None);
        assert_eq!(overview.distros[1].host_id, None);
    }

    #[test]
    fn a_turned_on_distro_without_progress_is_starting() {
        let listing = Listing {
            available: true,
            distros: vec![distro("Ubuntu", false)],
            error: None,
        };
        let overview = overview(&listing, &[entry("Ubuntu", true, None)], &HashMap::new());
        assert_eq!(overview.distros[0].status, Status::Starting);
    }

    #[test]
    fn a_turned_on_distro_that_is_gone_is_an_error_until_turned_off() {
        let listing = Listing {
            available: true,
            distros: vec![distro("Ubuntu", false)],
            error: None,
        };
        let overview = overview(
            &listing,
            &[entry("Arch", true, Some("dev-a"))],
            &HashMap::new(),
        );
        let gone = &overview.distros[1];
        assert_eq!(gone.distro.name, "Arch");
        assert_eq!(gone.status, Status::Error);
        assert!(gone.error.as_deref().unwrap().contains("Turn it off"));

        // A failed listing isn't evidence the distro is gone.
        let failed = Listing {
            available: true,
            distros: Vec::new(),
            error: Some("wsl.exe failed".into()),
        };
        let overview = super::overview(&failed, &[entry("Arch", true, None)], &HashMap::new());
        assert!(overview.distros.is_empty());
        assert_eq!(overview.error.as_deref(), Some("wsl.exe failed"));
    }

    #[test]
    fn views_serialize_flat_for_clients() {
        let view = DistroView {
            distro: distro("Ubuntu", false),
            enabled: true,
            status: Status::Pairing,
            host_id: None,
            error: None,
        };
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "name": "Ubuntu",
                "isDefault": true,
                "state": "running",
                "version": 2,
                "hidden": false,
                "enabled": true,
                "status": "pairing",
            })
        );
    }

    #[test]
    fn a_new_project_in_a_connected_distro_moves_to_its_device() {
        let host_of = |distro: &str| (distro == "Ubuntu").then(|| "dev-wsl".to_owned());
        let params = json!({
            "op": "createSpace",
            "spaceId": "s1",
            "deviceId": "dev-win",
            "path": r"\\wsl.localhost\Ubuntu\home\me\repo",
            "gitDetected": true,
        });
        assert_eq!(
            handoff_space(&params, "dev-win", host_of),
            Some(json!({
                "op": "createSpace",
                "spaceId": "s1",
                "deviceId": "dev-wsl",
                "path": "/home/me/repo",
                "gitDetected": true,
            }))
        );
        // Another device's project, another op, a Windows folder, or a
        // distro that isn't connected: left alone.
        assert_eq!(handoff_space(&params, "dev-other", host_of), None);
        let mut chat = params.clone();
        chat["op"] = json!("createChat");
        assert_eq!(handoff_space(&chat, "dev-win", host_of), None);
        let mut windows = params.clone();
        windows["path"] = json!(r"C:\Users\me\repo");
        assert_eq!(handoff_space(&windows, "dev-win", host_of), None);
        let mut debian = params.clone();
        debian["path"] = json!(r"\\wsl$\Debian\home\me");
        assert_eq!(handoff_space(&debian, "dev-win", host_of), None);
    }

    #[tokio::test]
    async fn turning_on_needs_wsl_and_a_valid_name() {
        let dir = tempfile::tempdir().unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let hosts = WslHosts::new(dir.path(), peers.clone());
        let bad = hosts
            .dispatch(
                methods::SET_WSL_DISTRO_ENABLED,
                json!({ "name": "../etc", "enabled": true }),
            )
            .await
            .err()
            .unwrap();
        assert!(bad.to_string().contains("isn't a WSL distro name"), "{bad}");
        #[cfg(not(windows))]
        {
            let error = hosts
                .dispatch(
                    methods::SET_WSL_DISTRO_ENABLED,
                    json!({ "name": "Ubuntu", "enabled": true }),
                )
                .await
                .err()
                .unwrap();
            assert!(error.to_string().contains("isn't available"), "{error}");
            assert!(store::load(dir.path()).is_empty());
        }
        peers.stop();
    }

    #[tokio::test]
    async fn turning_off_saves_and_forgets_the_host() {
        let dir = tempfile::tempdir().unwrap();
        store::save(dir.path(), &[entry("Ubuntu", true, Some("dev-u"))]).unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let hosts = WslHosts::new(dir.path(), peers.clone());
        let reply = hosts
            .dispatch(
                methods::SET_WSL_DISTRO_ENABLED,
                json!({ "name": "Ubuntu", "enabled": false }),
            )
            .await
            .unwrap();
        assert!(matches!(reply, RpcReply::Value(_)));
        let saved = store::load(dir.path());
        assert_eq!(saved.len(), 1);
        assert!(!saved[0].enabled);
        assert_eq!(saved[0].host_id, None);
        // The ports are kept for next time.
        assert_eq!((saved[0].ipc_port, saved[0].link_port), (1, 2));
        peers.stop();
    }

    /// A sign-in on a distro's device lands on Windows' localhost by WSL's
    /// own forwarding; other devices still get the tunnel.
    #[tokio::test]
    async fn only_turned_on_distros_share_this_computers_loopback() {
        let dir = tempfile::tempdir().unwrap();
        store::save(
            dir.path(),
            &[
                entry("Ubuntu", true, Some("dev-u")),
                entry("Debian", false, Some("dev-d")),
            ],
        )
        .unwrap();
        let peers = RemotePeers::new(dir.path(), "me");
        let hosts = WslHosts::new(dir.path(), peers.clone());
        assert!(hosts.shares_loopback("dev-u"));
        assert!(!hosts.shares_loopback("dev-d"));
        assert!(!hosts.shares_loopback("a-mac-over-the-network"));
        peers.stop();
    }
}
