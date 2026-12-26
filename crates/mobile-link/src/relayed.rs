//! WSL distros through Direct Link on the phones (docs/design/wsl.md §2.9,
//! W7c): which devices a paired Windows computer relays to offer as places to
//! work, their names, and how New session lists their projects.
//!
//! A Windows engine lists its distros among its devices with
//! `relayed-device` (and, signed in, its Cloud computers with
//! `cloud-computer` too, which have their own flow: Run on → Cloud). The
//! phone works in a distro through the Windows computer, which checks the
//! phone's own grant (`policy::check_relayed`), so nothing here widens what
//! the phone may do.

use std::collections::HashMap;

/// `relayed-device` on a device row: the host reaches it for this phone.
pub const RELAYED_DEVICE: &str = "relayed-device";
/// `cloud-computer` on a device row: one of the account's Cloud computers.
pub const CLOUD_COMPUTER: &str = "cloud-computer";

/// A device row as the host lists it in `WatchDevices`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RelayedDevice {
    pub id: String,
    pub name: String,
    pub capabilities: Vec<String>,
}

/// A project row (`WatchSpaces`), with the name the app shows for it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectRow {
    pub id: String,
    pub device_id: String,
    pub name: String,
    pub deleted: bool,
}

/// One group of New session's project list: the computer's own projects
/// (`device_id` is the host, no `title`), then one per distro, titled with
/// its name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProjectSection {
    pub device_id: String,
    pub title: Option<String>,
    pub project_ids: Vec<String>,
}

/// The WSL distros (and any other relayed computer that isn't a Cloud
/// computer) among a host's devices, by name. The host's own row and Cloud
/// computers are left out.
#[uniffi::export]
pub fn relayed_distros(host_id: String, devices: Vec<RelayedDevice>) -> Vec<RelayedDevice> {
    let mut distros: Vec<RelayedDevice> = devices
        .into_iter()
        .filter(|device| device.id != host_id)
        .filter(|device| has(device, RELAYED_DEVICE) && !has(device, CLOUD_COMPUTER))
        .collect();
    distros.sort_by(|a, b| (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id)));
    distros.dedup_by(|a, b| a.id == b.id);
    distros
}

/// What a distro is called away from its Windows computer:
/// "Ubuntu (WSL) on Studio", as the desktop names it (`remote_peers`), since
/// every Windows computer may have an "Ubuntu (WSL)".
#[uniffi::export]
pub fn relayed_device_name(device_name: String, host_name: String) -> String {
    let device = device_name.trim();
    let device = if device.is_empty() {
        "WSL distro"
    } else {
        device
    };
    let host = host_name.trim();
    if host.is_empty() {
        device.to_owned()
    } else {
        format!("{device} on {host}")
    }
}

/// New session's projects on `host_id`: its own first, then each distro's
/// under the distro's name (distros as [`relayed_distros`] orders them),
/// projects by name. Deleted projects, and those of devices that are neither
/// the host nor one of `distros`, are left out; a distro without projects
/// has no section.
#[uniffi::export]
pub fn project_sections(
    host_id: String,
    distros: Vec<RelayedDevice>,
    projects: Vec<ProjectRow>,
) -> Vec<ProjectSection> {
    let mut by_device: HashMap<&str, Vec<&ProjectRow>> = HashMap::new();
    for project in projects.iter().filter(|p| !p.deleted) {
        by_device
            .entry(project.device_id.as_str())
            .or_default()
            .push(project);
    }
    let ids = |device: &str| -> Vec<String> {
        let mut rows = by_device.get(device).cloned().unwrap_or_default();
        rows.sort_by(|a, b| (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id)));
        rows.into_iter().map(|p| p.id.clone()).collect()
    };
    let mut sections = vec![ProjectSection {
        device_id: host_id.clone(),
        title: None,
        project_ids: ids(&host_id),
    }];
    for distro in relayed_distros(host_id.clone(), distros) {
        let project_ids = ids(&distro.id);
        if !project_ids.is_empty() {
            sections.push(ProjectSection {
                title: Some(if distro.name.trim().is_empty() {
                    "WSL distro".to_owned()
                } else {
                    distro.name.clone()
                }),
                device_id: distro.id,
                project_ids,
            });
        }
    }
    sections
}

fn has(device: &RelayedDevice, capability: &str) -> bool {
    device.capabilities.iter().any(|c| c == capability)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, capabilities: &[&str]) -> RelayedDevice {
        RelayedDevice {
            id: id.into(),
            name: name.into(),
            capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn project(id: &str, device_id: &str, name: &str) -> ProjectRow {
        ProjectRow {
            id: id.into(),
            device_id: device_id.into(),
            name: name.into(),
            deleted: false,
        }
    }

    #[test]
    fn distros_are_the_relayed_devices_that_arent_cloud_computers() {
        let devices = vec![
            device("win", "Gaming PC", &["direct-link"]),
            device("ubuntu", "Ubuntu (WSL)", &[RELAYED_DEVICE]),
            device("cloud", "Cloud computer", &[RELAYED_DEVICE, CLOUD_COMPUTER]),
            device("debian", "Debian (WSL)", &[RELAYED_DEVICE]),
            device("laptop", "Laptop", &[]),
            device("ubuntu", "Ubuntu (WSL)", &[RELAYED_DEVICE]),
        ];
        let ids: Vec<String> = relayed_distros("win".into(), devices)
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(ids, ["debian", "ubuntu"]);
        // The host never relays itself.
        assert!(
            relayed_distros(
                "ubuntu".into(),
                vec![device("ubuntu", "U", &[RELAYED_DEVICE])]
            )
            .is_empty()
        );
    }

    #[test]
    fn a_distro_is_named_after_its_windows_computer() {
        assert_eq!(
            relayed_device_name("Ubuntu (WSL)".into(), "Gaming PC".into()),
            "Ubuntu (WSL) on Gaming PC"
        );
        assert_eq!(
            relayed_device_name(" ".into(), "Gaming PC".into()),
            "WSL distro on Gaming PC"
        );
        assert_eq!(
            relayed_device_name("Ubuntu (WSL)".into(), "".into()),
            "Ubuntu (WSL)"
        );
    }

    #[test]
    fn new_session_lists_the_hosts_projects_then_each_distros() {
        let distros = vec![
            device("ubuntu", "Ubuntu (WSL)", &[RELAYED_DEVICE]),
            device("debian", "Debian (WSL)", &[RELAYED_DEVICE]),
            device("empty", "Alpine (WSL)", &[RELAYED_DEVICE]),
            device("cloud", "Cloud computer", &[RELAYED_DEVICE, CLOUD_COMPUTER]),
        ];
        let mut gone = project("gone", "ubuntu", "old");
        gone.deleted = true;
        let projects = vec![
            project("w2", "win", "web"),
            project("u1", "ubuntu", "api"),
            project("w1", "win", "Api"),
            project("d1", "debian", "dots"),
            project("c1", "cloud", "billing"),
            project("o1", "other-paired-host", "secret"),
            gone,
        ];
        let sections = project_sections("win".into(), distros, projects);
        assert_eq!(
            sections,
            vec![
                ProjectSection {
                    device_id: "win".into(),
                    title: None,
                    project_ids: vec!["w1".into(), "w2".into()],
                },
                ProjectSection {
                    device_id: "debian".into(),
                    title: Some("Debian (WSL)".into()),
                    project_ids: vec!["d1".into()],
                },
                ProjectSection {
                    device_id: "ubuntu".into(),
                    title: Some("Ubuntu (WSL)".into()),
                    project_ids: vec!["u1".into()],
                },
            ]
        );
        // No distros: the host's own, as before.
        let own = project_sections("win".into(), vec![], vec![project("u1", "ubuntu", "api")]);
        assert_eq!(own.len(), 1);
        assert!(own[0].project_ids.is_empty());
    }
}
