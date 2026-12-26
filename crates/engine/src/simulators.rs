//! iOS Simulators and Android Emulators, as t3code's Device panel: the
//! engine installs and supervises Expo Device Hub, which discovers, boots
//! and streams them on this machine, and the session side pane's Simulators
//! surface shows and drives them. ("Devices" in Halterio are the computers
//! running an engine, hence the name.)
//!
//! Nothing is downloaded or started until the user enables the hub in the
//! Simulators surface's setup (`ConfigureSimulators {enabled: true}`); after
//! that the hub starts on demand, the first time simulators are listed or
//! opened. It is installed with npm at a pinned version into Halterio's
//! managed tool prefix (`halterio_harness::npm_tools`) and runs on loopback
//! behind a session token (`hub.rs`). Agents reach simulators through the
//! MCP simulator tools only after the user grants agent access in the same
//! setup.
//!
//! Local only, like Computer Use: the RPCs are not device-addressable and
//! the device-room relay refuses them ([`refuse_over_relay`]), and the
//! viewport streams from the hub's loopback origin directly.

pub mod hub;
pub mod sdk;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// Hub restarts back off from 1s to this; a hub that ran for a minute
/// resets the delay.
const RESTART_MAX_DELAY: Duration = Duration::from_secs(30);
const RESTART_STABLE_UPTIME: Duration = Duration::from_secs(60);
const LIST_TIMEOUT: Duration = Duration::from_secs(15);
const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimulatorPlatform {
    Ios,
    Android,
}

impl SimulatorPlatform {
    pub fn label(self) -> &'static str {
        match self {
            SimulatorPlatform::Ios => "iOS",
            SimulatorPlatform::Android => "Android",
        }
    }

    /// The hub's route prefix for this platform's streaming server.
    pub fn vendor(self) -> &'static str {
        match self {
            SimulatorPlatform::Ios => "/vendor/serve-sim",
            SimulatorPlatform::Android => "/vendor/serve-emu",
        }
    }
}

/// The user's choices, saved in `simulators.json` under the data directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SimulatorSettings {
    /// Device hub on: Halterio may install and run it.
    pub enabled: bool,
    /// Agents may list, open, look at and close simulators.
    pub agent_access: bool,
    /// The setup steps were completed once; the surface shows simulators.
    pub onboarding_completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformSupport {
    pub platform: SimulatorPlatform,
    pub available: bool,
    /// What to install, when unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HubStatus {
    /// Disabled, or enabled and not needed yet.
    #[default]
    Stopped,
    Installing,
    Starting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Simulator {
    /// Simulator UDID, emulator serial, or the AVD name of a stopped emulator.
    pub id: String,
    pub name: String,
    pub platform: SimulatorPlatform,
    /// `iOS 18.5`, `Android 15`.
    pub version: String,
    pub booted: bool,
    #[serde(default)]
    pub physical: bool,
}

/// Where the viewport reaches the hub. Local only, never relayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubEndpoint {
    pub origin: String,
    pub token: String,
}

/// The device an agent opened last, so the viewport can show it in that
/// chat's side pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOpened {
    pub device_id: String,
    pub platform: SimulatorPlatform,
    /// The chat whose agent opened it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    pub seq: u64,
}

/// Everything the Simulators surface shows. Streamed by `WatchSimulators`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimulatorsView {
    pub settings: SimulatorSettings,
    /// Empty until the first check.
    pub platforms: Vec<PlatformSupport>,
    pub hub: HubStatus,
    /// The pinned hub version is installed.
    pub hub_installed: bool,
    pub hub_version: String,
    /// Progress while installing, the failure when failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub simulators: Vec<Simulator>,
    /// The simulators were listed since the hub started.
    pub listed: bool,
    /// Discovery problems that left the list incomplete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Simulators being booted or shut down.
    pub busy: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<HubEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_opened: Option<AgentOpened>,
}

/// A partial settings update; absent fields keep their value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub enabled: Option<bool>,
    pub agent_access: Option<bool>,
    pub onboarding_completed: Option<bool>,
}

#[derive(Debug, thiserror::Error)]
pub enum SimulatorsError {
    #[error("The device hub is off. Turn it on in the Simulators side pane (Set up simulators).")]
    Disabled,
    #[error(
        "Agent access to simulators is off. Ask the user to allow it in the Simulators side \
         pane (Set up simulators → Agent access)."
    )]
    AgentAccess,
    #[error("No {0} simulator named or identified by {1:?}. List simulators to see what exists.")]
    UnknownSimulator(&'static str, String),
    #[error("{0}")]
    Failed(String),
}

/// The process-wide instance, created by [`init`] when an engine opens its
/// data directory.
static SERVICE: OnceLock<Arc<Simulators>> = OnceLock::new();

/// Create the service for this data directory (the first call wins).
pub fn init(data_dir: &Path) {
    let _ = SERVICE.get_or_init(|| Arc::new(Simulators::new(data_dir.to_path_buf())));
}

pub fn service() -> Option<&'static Arc<Simulators>> {
    SERVICE.get()
}

/// The Simulators RPC methods.
pub fn is_method(method: &str) -> bool {
    use halterio_rpc::methods;
    matches!(
        method,
        methods::SIMULATORS_STATUS
            | methods::WATCH_SIMULATORS
            | methods::CONFIGURE_SIMULATORS
            | methods::REFRESH_SIMULATORS
            | methods::OPEN_SIMULATOR
            | methods::SHUTDOWN_SIMULATOR
            | methods::SIMULATOR_SCREENSHOT
    )
}

/// Wrap the service the device-room relay serves so remote peers can
/// neither turn the hub on nor see or drive this machine's simulators.
pub fn refuse_over_relay(
    inner: Arc<dyn halterio_rpc::RpcService>,
) -> Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            if is_method(method) {
                return Err(halterio_rpc::RpcError::Failed(
                    "Simulators are only available on the device itself".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

struct Running {
    origin: String,
    token: String,
    stop: CancellationToken,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    /// Bumped per started hub; a supervisor restarts only its own.
    generation: u64,
    restart_delay: Duration,
    agent_seq: u64,
}

pub struct Simulators {
    data_dir: PathBuf,
    view: watch::Sender<SimulatorsView>,
    inner: Mutex<Inner>,
    /// One start (install, spawn) at a time.
    start_lock: tokio::sync::Mutex<()>,
    sdk: sdk::AndroidSdk,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct HubDevice {
    id: String,
    name: String,
    #[serde(default)]
    version: String,
    platform: SimulatorPlatform,
    #[serde(default)]
    booted: bool,
    #[serde(default)]
    physical: bool,
}

#[derive(Deserialize)]
struct HubError {
    message: String,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct HubDeviceList {
    #[serde(default)]
    simulators: Vec<HubDevice>,
    #[serde(default)]
    emulators: Vec<HubDevice>,
    #[serde(default)]
    errors: Vec<HubError>,
}

#[derive(Deserialize)]
struct HubActionResult {
    ok: bool,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    errors: Vec<HubError>,
}

impl HubActionResult {
    fn diagnostics(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(error) = &self.error {
            parts.push(error);
        }
        for error in &self.errors {
            parts.push(&error.message);
            if let Some(detail) = &error.error {
                parts.push(detail);
            }
        }
        let text = parts
            .into_iter()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        truncate(&text, 2000)
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max - 1;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// CoreSimulator can keep deleted devices whose plist is gone: noise, not a
/// discovery problem.
fn is_stale_simulator_error(error: &HubError) -> bool {
    error
        .message
        .starts_with("[apple-utils] Failed to read CoreSimulator plist at ")
        && error.message.ends_with("device.plist:")
        && error.error.as_deref().is_some_and(|e| e.contains("ENOENT"))
}

/// iOS before Android, running before stopped, then by name.
pub(crate) fn sort_devices(devices: &mut [Simulator]) {
    devices.sort_by(|a, b| {
        let rank = |d: &Simulator| (d.platform == SimulatorPlatform::Android, !d.booted);
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Hub devices plus the AVDs that are not running (the hub lists emulators
/// only once they boot).
pub(crate) fn merge_devices(list: HubDeviceListParts, avds: &[String]) -> Vec<Simulator> {
    let mut devices: Vec<Simulator> = list
        .devices
        .into_iter()
        .map(|d| Simulator {
            id: d.id,
            name: d.name,
            platform: d.platform,
            version: d.version,
            booted: d.booted,
            physical: d.physical,
        })
        .collect();
    for name in avds {
        let running = devices
            .iter()
            .any(|d| d.platform == SimulatorPlatform::Android && &d.name == name);
        if !running {
            devices.push(Simulator {
                id: name.clone(),
                name: name.clone(),
                platform: SimulatorPlatform::Android,
                version: "Android".into(),
                booted: false,
                physical: false,
            });
        }
    }
    sort_devices(&mut devices);
    devices
}

/// What `merge_devices` needs from a hub listing (tests build it directly).
pub(crate) struct HubDeviceListParts {
    devices: Vec<HubDevice>,
}

impl Simulators {
    fn new(data_dir: PathBuf) -> Self {
        let settings = load_settings(&data_dir);
        let sdk = sdk::android_sdk(&|key| std::env::var(key).ok());
        let view = SimulatorsView {
            settings,
            hub_installed: halterio_harness::npm_tools::installed(&hub::HUB).is_some(),
            hub_version: hub::HUB.version.into(),
            ..SimulatorsView::default()
        };
        Simulators {
            data_dir,
            view: watch::Sender::new(view),
            inner: Mutex::new(Inner::default()),
            start_lock: tokio::sync::Mutex::new(()),
            sdk,
            http: reqwest::Client::new(),
        }
    }

    fn state_dir(&self) -> PathBuf {
        self.data_dir.join("simulators")
    }

    fn settings_path(&self) -> PathBuf {
        self.data_dir.join("simulators.json")
    }

    pub fn view(&self) -> SimulatorsView {
        self.view.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<SimulatorsView> {
        self.view.subscribe()
    }

    fn update(&self, f: impl FnOnce(&mut SimulatorsView)) {
        self.view.send_if_modified(|view| {
            let before = view.clone();
            f(view);
            *view != before
        });
    }

    /// Re-check what this machine can run (the user installs Xcode or the
    /// SDK outside Halterio).
    pub async fn check_platforms(&self) {
        let platforms = sdk::platforms(&self.sdk).await;
        let installed = halterio_harness::npm_tools::installed(&hub::HUB).is_some();
        self.update(|view| {
            view.platforms = platforms;
            view.hub_installed = installed;
        });
    }

    pub fn settings(&self) -> SimulatorSettings {
        self.view.borrow().settings.clone()
    }

    /// Apply the user's choices. Turning the hub on starts it (installing it
    /// first if needed) in the background; turning it off stops it and
    /// withdraws agent access.
    pub async fn configure(self: &Arc<Self>, patch: SettingsPatch) -> Result<(), SimulatorsError> {
        let mut settings = self.settings();
        if let Some(enabled) = patch.enabled {
            settings.enabled = enabled;
            if !enabled {
                settings.agent_access = false;
            }
        }
        if let Some(agent) = patch.agent_access {
            settings.agent_access = agent && settings.enabled;
        }
        if let Some(done) = patch.onboarding_completed {
            settings.onboarding_completed = done;
        }
        save_settings(&self.settings_path(), &settings)
            .map_err(|e| SimulatorsError::Failed(format!("could not save device settings: {e}")))?;
        let enabled = settings.enabled;
        self.update(|view| view.settings = settings);
        if enabled {
            let this = self.clone();
            tokio::spawn(async move {
                let _ = this.refresh().await;
            });
        } else {
            self.stop_hub();
            self.update(|view| {
                view.hub = HubStatus::Stopped;
                view.detail = None;
                view.simulators.clear();
                view.listed = false;
                view.warning = None;
                view.busy.clear();
                view.endpoint = None;
                view.agent_opened = None;
            });
        }
        Ok(())
    }

    fn stop_hub(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.generation += 1;
        if let Some(running) = inner.running.take() {
            running.stop.cancel();
        }
    }

    fn endpoint(&self) -> Option<HubEndpoint> {
        let inner = self.inner.lock().unwrap();
        inner.running.as_ref().map(|r| HubEndpoint {
            origin: r.origin.clone(),
            token: r.token.clone(),
        })
    }

    /// The running hub, installing and starting it when needed.
    pub async fn ensure_ready(self: &Arc<Self>) -> Result<HubEndpoint, SimulatorsError> {
        if !self.settings().enabled {
            return Err(SimulatorsError::Disabled);
        }
        if let Some(endpoint) = self.endpoint() {
            return Ok(endpoint);
        }
        let _start = self.start_lock.lock().await;
        if let Some(endpoint) = self.endpoint() {
            return Ok(endpoint);
        }
        match self.start_hub().await {
            Ok(endpoint) => Ok(endpoint),
            Err(error) => {
                self.update(|view| {
                    view.hub = HubStatus::Failed;
                    view.detail = Some(error.clone());
                    view.endpoint = None;
                });
                Err(SimulatorsError::Failed(error))
            }
        }
    }

    async fn start_hub(self: &Arc<Self>) -> Result<HubEndpoint, String> {
        let entry = match halterio_harness::npm_tools::installed(&hub::HUB) {
            Some(entry) => entry,
            None => {
                if !halterio_harness::npm_tools::npm_available() {
                    return Err(
                        "The device hub installs with npm, which was not found. Install \
                                Node.js (it includes npm), then try again."
                            .into(),
                    );
                }
                self.update(|view| {
                    view.hub = HubStatus::Installing;
                    view.detail = Some(format!("Installing device hub {}…", hub::HUB.version));
                });
                let entry = halterio_harness::npm_tools::ensure(&hub::HUB, "device hub")
                    .await
                    .map_err(|e| format!("Installing the device hub failed: {e}"))?;
                self.update(|view| view.hub_installed = true);
                entry
            }
        };
        self.update(|view| {
            view.hub = HubStatus::Starting;
            view.detail = None;
        });
        let started = hub::start(&entry, &self.state_dir(), &self.sdk).await?;
        let endpoint = HubEndpoint {
            origin: started.origin.clone(),
            token: started.token.clone(),
        };
        let stop = CancellationToken::new();
        let generation = {
            let mut inner = self.inner.lock().unwrap();
            inner.generation += 1;
            inner.running = Some(Running {
                origin: started.origin,
                token: started.token,
                stop: stop.clone(),
            });
            inner.generation
        };
        self.update(|view| {
            view.hub = HubStatus::Ready;
            view.detail = None;
            view.endpoint = Some(endpoint.clone());
        });
        let this = self.clone();
        let state_dir = self.state_dir();
        let started_at = started.started;
        tokio::spawn(async move {
            let exited = hub::supervise(started.child, stop, state_dir).await;
            if exited {
                this.restart_after_exit(generation, started_at.elapsed())
                    .await;
            }
        });
        Ok(endpoint)
    }

    /// The hub died by itself: start it again with backoff, unless it was
    /// replaced or turned off meanwhile. Boxed: a restart starts a hub whose
    /// supervisor may restart it in turn.
    fn restart_after_exit(
        self: Arc<Self>,
        generation: u64,
        uptime: Duration,
    ) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(async move {
            let delay = {
                let mut inner = self.inner.lock().unwrap();
                if inner.generation != generation {
                    return;
                }
                inner.running = None;
                if uptime >= RESTART_STABLE_UPTIME {
                    inner.restart_delay = Duration::ZERO;
                }
                let delay = inner.restart_delay;
                inner.restart_delay = if delay.is_zero() {
                    Duration::from_secs(1)
                } else {
                    (delay * 2).min(RESTART_MAX_DELAY)
                };
                delay
            };
            self.update(|view| {
                view.hub = HubStatus::Starting;
                view.endpoint = None;
                view.detail = Some("The device hub stopped; restarting it…".into());
            });
            tokio::time::sleep(delay).await;
            let replaced = self.inner.lock().unwrap().generation != generation;
            if replaced || !self.settings().enabled {
                return;
            }
            if self.ensure_ready().await.is_ok() {
                let _ = self.list().await;
            }
        })
    }

    fn request(
        &self,
        endpoint: &HubEndpoint,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", endpoint.origin))
            .bearer_auth(&endpoint.token)
    }

    async fn post_action(
        &self,
        endpoint: &HubEndpoint,
        path: &str,
        body: serde_json::Value,
        timeout: Duration,
    ) -> Result<HubActionResult, SimulatorsError> {
        let response = self
            .request(endpoint, reqwest::Method::POST, path)
            .json(&body)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| SimulatorsError::Failed(format!("The device hub did not answer: {e}")))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        match serde_json::from_str::<HubActionResult>(&text) {
            Ok(result) => Ok(result),
            Err(_) => Err(SimulatorsError::Failed(format!(
                "The device hub answered {status}: {}",
                truncate(text.trim(), 500)
            ))),
        }
    }

    async fn list_avds(&self) -> Result<Vec<String>, String> {
        let Some(emulator) = self.sdk.emulator_path() else {
            return Ok(Vec::new());
        };
        let mut cmd = halterio_harness::process::Command::new(&emulator);
        cmd.arg("-list-avds")
            .stdin(halterio_harness::process::Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
            Ok(Ok(output)) if output.status.success() => {
                Ok(String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    // The emulator prints its own diagnostics on stdout too.
                    .filter(|l| !l.is_empty() && !l.starts_with("INFO") && !l.contains(' '))
                    .map(str::to_string)
                    .collect())
            }
            Ok(Ok(output)) => Err(format!(
                "Could not list Android virtual devices (emulator -list-avds, {}). Running \
                 devices are still listed.",
                output.status
            )),
            _ => Err(
                "Could not list Android virtual devices (emulator -list-avds did not \
                      finish). Running devices are still listed."
                    .into(),
            ),
        }
    }

    /// List devices (starting the hub if needed) and publish them.
    pub async fn list(self: &Arc<Self>) -> Result<Vec<Simulator>, SimulatorsError> {
        let endpoint = self.ensure_ready().await?;
        let response = self
            .request(&endpoint, reqwest::Method::GET, "/api/devices")
            .timeout(LIST_TIMEOUT)
            .send()
            .await
            .map_err(|e| SimulatorsError::Failed(format!("The device hub did not answer: {e}")))?;
        if !response.status().is_success() {
            return Err(SimulatorsError::Failed(format!(
                "The device hub could not list devices ({}).",
                response.status()
            )));
        }
        let list: HubDeviceList = response
            .json()
            .await
            .map_err(|e| SimulatorsError::Failed(format!("Unexpected device list: {e}")))?;
        let mut warnings: Vec<String> = list
            .errors
            .iter()
            .filter(|e| !is_stale_simulator_error(e))
            .map(|e| e.message.clone())
            .collect();
        let android = self
            .view
            .borrow()
            .platforms
            .iter()
            .any(|p| p.platform == SimulatorPlatform::Android && p.available);
        let avds = if android {
            match self.list_avds().await {
                Ok(avds) => avds,
                Err(warning) => {
                    warnings.push(warning);
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        let parts = HubDeviceListParts {
            devices: list.simulators.into_iter().chain(list.emulators).collect(),
        };
        let devices = merge_devices(parts, &avds);
        let warning = (!warnings.is_empty()).then(|| truncate(&warnings.join("\n"), 2000));
        self.update(|view| {
            view.simulators = devices.clone();
            view.listed = true;
            view.warning = warning;
        });
        Ok(devices)
    }

    /// Check platforms, then list devices when the hub is on. Failures are
    /// in the view (`detail`); this only reports them too.
    pub async fn refresh(self: &Arc<Self>) -> Result<Vec<Simulator>, SimulatorsError> {
        self.check_platforms().await;
        if !self.settings().enabled {
            return Err(SimulatorsError::Disabled);
        }
        self.list().await
    }

    /// Find a device by id, or by name for agents (case-insensitive).
    pub async fn find(
        self: &Arc<Self>,
        platform: Option<SimulatorPlatform>,
        key: &str,
    ) -> Result<Simulator, SimulatorsError> {
        let matches = |devices: &[Simulator]| {
            devices
                .iter()
                .filter(|d| platform.is_none_or(|p| d.platform == p))
                .find(|d| d.id == key)
                .or_else(|| {
                    devices
                        .iter()
                        .filter(|d| platform.is_none_or(|p| d.platform == p))
                        .find(|d| d.name.eq_ignore_ascii_case(key))
                })
                .cloned()
        };
        if let Some(device) = matches(&self.view.borrow().simulators) {
            return Ok(device);
        }
        let devices = self.list().await?;
        matches(&devices).ok_or_else(|| {
            SimulatorsError::UnknownSimulator(
                platform.map_or("", SimulatorPlatform::label),
                key.into(),
            )
        })
    }

    fn set_busy(&self, id: &str, busy: bool) {
        self.update(|view| {
            view.busy.retain(|b| b != id);
            if busy {
                view.busy.push(id.to_string());
            }
        });
    }

    /// Boot the device if it is off and attach its stream (iOS needs a
    /// serve-sim helper per simulator). Returns it running.
    pub async fn open(
        self: &Arc<Self>,
        platform: SimulatorPlatform,
        id: &str,
        agent: Option<Option<String>>,
    ) -> Result<Simulator, SimulatorsError> {
        let device = self.find(Some(platform), id).await?;
        let endpoint = self.ensure_ready().await?;
        self.set_busy(&device.id, true);
        let result = self.boot_and_attach(&endpoint, &device).await;
        self.set_busy(&device.id, false);
        let opened_id = result?;
        let devices = self.list().await.unwrap_or_default();
        let opened = devices
            .into_iter()
            .find(|d| d.platform == platform && (d.id == opened_id || d.name == device.name))
            .unwrap_or(Simulator {
                id: opened_id,
                booted: true,
                ..device
            });
        if let Some(caller) = agent {
            let seq = {
                let mut inner = self.inner.lock().unwrap();
                inner.agent_seq += 1;
                inner.agent_seq
            };
            let opened = AgentOpened {
                device_id: opened.id.clone(),
                platform,
                caller,
                seq,
            };
            self.update(|view| view.agent_opened = Some(opened));
        }
        Ok(opened)
    }

    async fn boot_and_attach(
        &self,
        endpoint: &HubEndpoint,
        device: &Simulator,
    ) -> Result<String, SimulatorsError> {
        let mut id = device.id.clone();
        if !device.booted {
            let result = self
                .post_action(
                    endpoint,
                    "/api/devices/boot",
                    serde_json::json!({
                        "platform": device.platform,
                        "id": device.id,
                        "name": device.name,
                    }),
                    BOOT_TIMEOUT,
                )
                .await?;
            if !result.ok {
                let diagnostics = result.diagnostics();
                return Err(SimulatorsError::Failed(if diagnostics.is_empty() {
                    format!("{} did not start.", device.name)
                } else {
                    format!("{} did not start: {diagnostics}", device.name)
                }));
            }
            id = result.serial.or(result.id).unwrap_or(id);
        }
        if device.platform == SimulatorPlatform::Ios {
            // Booting alone does not attach a serve-sim helper; the grid
            // start does both and is idempotent for a booted simulator.
            let result = self
                .post_action(
                    endpoint,
                    "/vendor/serve-sim/grid/api/start",
                    serde_json::json!({ "udid": id }),
                    BOOT_TIMEOUT,
                )
                .await?;
            if !result.ok {
                return Err(SimulatorsError::Failed(format!(
                    "Could not stream {}: {}",
                    device.name,
                    result.diagnostics()
                )));
            }
        }
        Ok(id)
    }

    /// Power the device off.
    pub async fn shutdown(
        self: &Arc<Self>,
        platform: SimulatorPlatform,
        id: &str,
    ) -> Result<(), SimulatorsError> {
        let device = self.find(Some(platform), id).await?;
        let endpoint = self.ensure_ready().await?;
        self.set_busy(&device.id, true);
        let result = async {
            if platform == SimulatorPlatform::Ios {
                // serve-sim's shutdown also closes its capture session, which
                // the generic one can leave cached across a reboot. It fails
                // for a simulator that is already off.
                let result = self
                    .post_action(
                        &endpoint,
                        "/vendor/serve-sim/grid/api/shutdown",
                        serde_json::json!({ "udid": device.id }),
                        LIST_TIMEOUT,
                    )
                    .await?;
                if result.ok {
                    return Ok(());
                }
                let still_on = self
                    .list()
                    .await?
                    .iter()
                    .any(|d| d.id == device.id && d.booted);
                if still_on {
                    return Err(SimulatorsError::Failed(format!(
                        "{} did not shut down: {}",
                        device.name,
                        result.diagnostics()
                    )));
                }
                return Ok(());
            }
            let result = self
                .post_action(
                    &endpoint,
                    "/api/devices/shutdown",
                    serde_json::json!({ "platform": platform, "id": device.id }),
                    LIST_TIMEOUT,
                )
                .await?;
            if result.ok {
                Ok(())
            } else {
                Err(SimulatorsError::Failed(format!(
                    "{} did not shut down: {}",
                    device.name,
                    result.diagnostics()
                )))
            }
        }
        .await;
        self.set_busy(&device.id, false);
        let _ = self.list().await;
        result
    }

    /// The device's screen as PNG.
    pub async fn screenshot(
        self: &Arc<Self>,
        platform: SimulatorPlatform,
        id: &str,
    ) -> Result<Vec<u8>, SimulatorsError> {
        let device = self.find(Some(platform), id).await?;
        if !device.booted {
            return Err(SimulatorsError::Failed(format!(
                "{} is not running. Open it first.",
                device.name
            )));
        }
        let endpoint = self.ensure_ready().await?;
        let path = format!(
            "{}/api/screenshot?device={}",
            platform.vendor(),
            url_encode(&device.id)
        );
        let response = self
            .request(&endpoint, reqwest::Method::POST, &path)
            .timeout(SCREENSHOT_TIMEOUT)
            .send()
            .await
            .map_err(|e| SimulatorsError::Failed(format!("The device hub did not answer: {e}")))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            return Err(SimulatorsError::Failed(format!(
                "Could not take a screenshot of {} ({status}): {}",
                device.name,
                truncate(text.trim(), 300)
            )));
        }
        response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| SimulatorsError::Failed(format!("Could not read the screenshot: {e}")))
    }

    /// Agents may use devices only with the user's go-ahead.
    pub fn check_agent_access(&self) -> Result<(), SimulatorsError> {
        let settings = self.settings();
        if !settings.enabled {
            return Err(SimulatorsError::Disabled);
        }
        if !settings.agent_access {
            return Err(SimulatorsError::AgentAccess);
        }
        Ok(())
    }
}

/// Percent-encode a query value (device ids are UDIDs, serials or AVD names).
pub fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The saved settings, for a viewport sharing this data directory: it
/// watches simulators from startup only when agents may open them.
pub fn saved_settings(data_dir: &Path) -> SimulatorSettings {
    load_settings(data_dir)
}

fn load_settings(data_dir: &Path) -> SimulatorSettings {
    std::fs::read_to_string(data_dir.join("simulators.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_settings(path: &Path, settings: &SimulatorSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}
