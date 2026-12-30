//! WSL distros as machines in New project (docs/design/wsl.md §2.8).
//!
//! A distro that's already connected is a device like any other: its engine
//! is a paired host, so it's in `WatchDevices`. The ones that aren't yet get
//! a row too ("Ubuntu (WSL)", "Set up"): picking it turns the distro on (as
//! Settings → Devices → WSL does), shows its progress on the row, and once
//! its engine is connected the picker moves on to that machine's locations,
//! where its home folder and repositories are.

use gpui::{Context, SharedString, Subscription, Task};
use halterio_proto::Device;
use halterio_rpc::methods;

use super::Shell;
use crate::settings::wsl::{WslOverview, status_label};

/// Placeholder device ids for distros that aren't devices yet.
const DEVICE_PREFIX: &str = "wsl-distro:";

/// The picker's view of the distros, while New project is open.
#[derive(Default)]
pub(super) struct WslMachines {
    overview: Option<WslOverview>,
    /// The distro the person picked, while its engine is set up.
    setting_up: Option<String>,
    watch: Option<Task<()>>,
    enable: Option<Task<()>>,
    /// Devices arrive in app state; the picked distro's may be the last
    /// thing it waits for.
    devices: Option<Subscription>,
}

/// The distro a placeholder row stands for.
pub(super) fn distro_of(device_id: &str) -> Option<&str> {
    device_id.strip_prefix(DEVICE_PREFIX)
}

/// Whether `device` is a WSL distro of this computer. Windows forwards a
/// distro's localhost ports to its own.
pub(super) fn is_distro(device: &Device) -> bool {
    cfg!(windows) && device.platform == "linux" && device.name.ends_with(" (WSL)")
}

/// How a distro's machine is named, here and by its engine.
fn machine_name(distro: &str) -> String {
    format!("{distro} (WSL)")
}

fn machine(id: String, distro: &str) -> Device {
    Device {
        id,
        name: machine_name(distro),
        platform: "linux".into(),
        last_seen_at: None,
        created_at: None,
        version: None,
        cursor_sdk_version: None,
        capabilities: Vec::new(),
    }
}

/// Rows for the distros that aren't among `devices` yet, after them. Pure.
pub(super) fn offered(overview: Option<&WslOverview>, devices: &[Device]) -> Vec<Device> {
    let Some(overview) = overview.filter(|overview| overview.available) else {
        return Vec::new();
    };
    overview
        .distros
        .iter()
        .filter(|distro| {
            !distro
                .host_id
                .as_deref()
                .is_some_and(|id| devices.iter().any(|device| device.id == id))
        })
        .map(|distro| machine(format!("{DEVICE_PREFIX}{}", distro.name), &distro.name))
        .collect()
}

/// What a distro's row says where devices show their online dot. Pure.
pub(super) fn note(machines: &WslMachines, distro: &str) -> &'static str {
    let found = machines
        .overview
        .as_ref()
        .and_then(|overview| overview.distros.iter().find(|d| d.name == distro));
    match found {
        // Paired, but its device (and its link) isn't here yet.
        Some(found) if found.enabled && found.status == "connected" => "Connecting\u{2026}",
        Some(found) if found.enabled => status_label(found).unwrap_or("Starting\u{2026}"),
        _ if machines.setting_up.as_deref() == Some(distro) => "Starting\u{2026}",
        _ => "Set up",
    }
}

/// What the picked distro's latest status means for the picker. Pure.
#[derive(Debug, PartialEq)]
enum Progress {
    /// Its engine is connected: this is the machine to continue on.
    Ready(Device),
    /// Not yet; the engine retries on its own, so an error may clear.
    Waiting(Option<String>),
}

/// Paired isn't enough: calls to the distro's device only go through once
/// its link is up, which is when its device row arrives in `devices`.
fn progress(overview: &WslOverview, distro: &str, devices: &[Device]) -> Progress {
    let Some(found) = overview.distros.iter().find(|d| d.name == distro) else {
        return Progress::Waiting(Some(format!("{distro} is no longer listed by WSL.")));
    };
    match (found.status.as_str(), found.host_id.as_deref()) {
        ("connected", Some(id)) => match devices.iter().find(|device| device.id == id) {
            Some(device) => Progress::Ready(device.clone()),
            None => Progress::Waiting(None),
        },
        ("error", _) => Progress::Waiting(
            found
                .error
                .clone()
                .or_else(|| Some(format!("Couldn’t connect to {distro}."))),
        ),
        _ => Progress::Waiting(None),
    }
}

impl Shell {
    /// New project opened: follow the distros for their rows. Off Windows,
    /// or on an engine without WSL support, there are none.
    pub(super) fn add_space_watch_wsl(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let Ok(mut rx) = engine
                .client()
                .subscribe_scoped(methods::WATCH_WSL_DISTROS, serde_json::json!({}))
                .await
            else {
                return;
            };
            while let Some(value) = rx.recv().await {
                let Ok(overview) = serde_json::from_value::<WslOverview>(value) else {
                    continue;
                };
                if this
                    .update(cx, |shell, cx| shell.add_space_wsl_changed(overview, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let devices = cx.observe(&self.state, |shell, _, cx| shell.add_space_wsl_recheck(cx));
        if let Some(flow) = self.add_space.as_mut() {
            flow.wsl.watch = Some(task);
            flow.wsl.devices = Some(devices);
        }
    }

    /// App state changed: the picked distro's device may have arrived.
    fn add_space_wsl_recheck(&mut self, cx: &mut Context<Self>) {
        let waiting = self
            .add_space_wsl()
            .is_some_and(|wsl| wsl.setting_up.is_some() && wsl.overview.is_some());
        if !waiting {
            return;
        }
        let overview = self
            .add_space_wsl()
            .and_then(|wsl| wsl.overview.clone())
            .unwrap_or_default();
        self.add_space_wsl_changed(overview, cx);
    }

    pub(super) fn add_space_wsl(&self) -> Option<&WslMachines> {
        self.add_space.as_ref().map(|flow| &flow.wsl)
    }

    /// The rows to add after the devices.
    pub(super) fn add_space_wsl_devices(&self, devices: &[Device]) -> Vec<Device> {
        self.add_space_wsl()
            .map(|wsl| offered(wsl.overview.as_ref(), devices))
            .unwrap_or_default()
    }

    /// A distro's row was picked: turn it on, then wait for its engine.
    pub(super) fn add_space_pick_wsl(&mut self, distro: String, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            crate::user_error::toast_engine_unavailable(&self.state, cx);
            return;
        };
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        flow.error = None;
        flow.wsl.setting_up = Some(distro.clone());
        let params = serde_json::json!({ "name": distro, "enabled": true });
        flow.wsl.enable = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::SET_WSL_DISTRO_ENABLED, params)
                .await;
            let _ = this.update(cx, |shell, cx| {
                match result {
                    Ok(value) => {
                        if let Ok(overview) = serde_json::from_value::<WslOverview>(value) {
                            shell.add_space_wsl_changed(overview, cx);
                        }
                    }
                    Err(error) => {
                        if let Some(flow) = shell.add_space.as_mut() {
                            flow.wsl.setting_up = None;
                            flow.error = Some(
                                crate::user_error::describe(&format!("turn on {distro}"), &error)
                                    .into(),
                            );
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_space_wsl_changed(&mut self, overview: WslOverview, cx: &mut Context<Self>) {
        let devices = self.state.read(cx).devices.clone();
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        let picked = flow
            .wsl
            .setting_up
            .as_deref()
            .map(|distro| (distro.to_owned(), progress(&overview, distro, &devices)));
        flow.wsl.overview = Some(overview);
        match picked {
            Some((_, Progress::Ready(device))) => {
                flow.wsl.setting_up = None;
                flow.error = None;
                self.add_space_pick_device(device, cx);
            }
            Some((distro, Progress::Waiting(error))) => {
                flow.error = error.map(|error| {
                    SharedString::from(crate::user_error::quiet(
                        &format!("connect to {distro}"),
                        error,
                    ))
                });
            }
            None => {}
        }
        cx.notify();
    }
}

#[cfg(feature = "project-palette-fixture")]
impl Shell {
    /// `new-project-fixture` with `HALTERIO_WSL=1`: Ubuntu connected (its
    /// device is `wsl-ubuntu`) and Debian not set up; `HALTERIO_WSL=setup`
    /// shows Debian part-way through setup instead.
    pub fn fixture_wsl_machines(&mut self, cx: &mut Context<Self>) {
        let Some(mode) = std::env::var("HALTERIO_WSL").ok() else {
            return;
        };
        let Some(flow) = self.add_space.as_mut() else {
            return;
        };
        if flow.wsl.overview.is_some() {
            return;
        }
        let setup = mode == "setup";
        flow.wsl.overview = serde_json::from_value(serde_json::json!({
            "available": true,
            "distros": [
                {"name": "Ubuntu", "isDefault": true, "state": "running", "version": 2,
                 "enabled": true, "status": "connected", "hostId": "wsl-ubuntu"},
                {"name": "Debian", "state": "stopped", "version": 2, "enabled": setup,
                 "status": if setup { "installing" } else { "off" }},
            ],
        }))
        .ok();
        if setup {
            flow.wsl.setting_up = Some("Debian".into());
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::wsl::WslDistro;

    fn distro(name: &str, enabled: bool, status: &str, host: Option<&str>) -> WslDistro {
        WslDistro {
            name: name.into(),
            is_default: false,
            state: "running".into(),
            version: 2,
            enabled,
            status: status.into(),
            host_id: host.map(str::to_owned),
            error: None,
        }
    }

    fn overview(distros: Vec<WslDistro>) -> WslOverview {
        WslOverview {
            available: true,
            distros,
            error: None,
        }
    }

    #[test]
    fn distros_that_arent_devices_yet_are_offered_as_machines() {
        let connected = machine("host-1".into(), "Ubuntu");
        let wsl = overview(vec![
            distro("Ubuntu", true, "connected", Some("host-1")),
            distro("Debian", false, "off", None),
            // Turned on, paired before, but its engine isn't up right now.
            distro("Fedora", true, "starting", Some("host-2")),
        ]);
        let rows = offered(Some(&wsl), std::slice::from_ref(&connected));
        let ids: Vec<_> = rows.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["wsl-distro:Debian", "wsl-distro:Fedora"]);
        assert_eq!(rows[0].name, "Debian (WSL)");
        assert_eq!(distro_of(&rows[0].id), Some("Debian"));
        assert_eq!(distro_of("host-1"), None);
        // No WSL here (another OS, or no wsl.exe): no rows.
        let none = WslOverview::default();
        assert!(offered(Some(&none), &[]).is_empty());
        assert!(offered(None, &[]).is_empty());
    }

    #[test]
    fn a_rows_note_follows_its_setup() {
        let mut machines = WslMachines::default();
        assert_eq!(note(&machines, "Ubuntu"), "Set up");
        machines.setting_up = Some("Ubuntu".into());
        assert_eq!(note(&machines, "Ubuntu"), "Starting\u{2026}");
        machines.overview = Some(overview(vec![distro("Ubuntu", true, "installing", None)]));
        assert_eq!(note(&machines, "Ubuntu"), "Installing Halterio\u{2026}");
        machines.overview = Some(overview(vec![distro("Ubuntu", true, "error", None)]));
        assert_eq!(note(&machines, "Ubuntu"), "Not connected");
        let paired = distro("Ubuntu", true, "connected", Some("host-1"));
        machines.overview = Some(overview(vec![paired]));
        assert_eq!(note(&machines, "Ubuntu"), "Connecting\u{2026}");
    }

    #[test]
    fn the_picked_distro_continues_once_connected() {
        let paired = overview(vec![distro("Ubuntu", true, "connected", Some("host-1"))]);
        // Paired, but its link (and so its device row) isn't up yet: calls
        // to it would fail, so wait.
        assert_eq!(progress(&paired, "Ubuntu", &[]), Progress::Waiting(None));
        let mut known = machine("host-1".into(), "Ubuntu");
        known.version = Some("0.4.0".into());
        assert_eq!(
            progress(&paired, "Ubuntu", std::slice::from_ref(&known)),
            Progress::Ready(known)
        );
        let pairing = overview(vec![distro("Ubuntu", true, "pairing", None)]);
        assert_eq!(progress(&pairing, "Ubuntu", &[]), Progress::Waiting(None));
        let mut failed = distro("Ubuntu", true, "error", None);
        failed.error = Some("needs glibc 2.35".into());
        assert_eq!(
            progress(&overview(vec![failed]), "Ubuntu", &[]),
            Progress::Waiting(Some("needs glibc 2.35".into()))
        );
        assert!(matches!(
            progress(&overview(vec![]), "Ubuntu", &[]),
            Progress::Waiting(Some(_))
        ));
    }
}
