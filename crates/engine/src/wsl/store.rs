//! `{data_dir}/wsl/distros.json`: which distros the user turned on, the
//! loopback ports their engines use, and the paired host each became.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub enabled: bool,
    /// The distro engine's IPC port (`HALTERIO_IPC_PORT`), on 127.0.0.1.
    #[serde(default)]
    pub ipc_port: u16,
    /// Its Direct Link listener's port, on 127.0.0.1.
    #[serde(default)]
    pub link_port: u16,
    /// The paired host's device id, once paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// The app version the running engine was started from, so an update
    /// replaces an engine left running by the previous version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launched_version: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    distros: Vec<Entry>,
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("wsl").join("distros.json")
}

/// The saved entries. A missing or unreadable file is no entries: the user
/// turns the distros on again rather than the engine failing to start.
pub fn load(data_dir: &Path) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(path(data_dir)) else {
        return Vec::new();
    };
    match serde_json::from_str::<File>(&text) {
        Ok(file) => file.distros,
        Err(error) => {
            tracing::warn!(%error, "wsl: ignoring an unreadable distros.json");
            Vec::new()
        }
    }
}

/// Replace the file atomically (write beside it, then rename).
pub fn save(data_dir: &Path, entries: &[Entry]) -> std::io::Result<()> {
    let target = path(data_dir);
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(&File {
        distros: entries.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    let partial = target.with_extension("json.partial");
    std::fs::write(&partial, json)?;
    std::fs::rename(&partial, &target)
}

/// Two loopback ports nothing on this machine listens on now. The distro's
/// engine binds them inside WSL, and WSL 2 forwards them to Windows'
/// loopback, so they must be free on the Windows side.
pub fn free_ports() -> std::io::Result<(u16, u16)> {
    let first = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let second = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok((first.local_addr()?.port(), second.local_addr()?.port()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_round_trip_and_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_empty());
        let entries = vec![
            Entry {
                name: "Ubuntu".into(),
                enabled: true,
                ipc_port: 41000,
                link_port: 41001,
                host_id: Some("dev-1".into()),
                launched_version: Some("0.4.0".into()),
            },
            Entry {
                name: "Debian".into(),
                ..Entry::default()
            },
        ];
        save(dir.path(), &entries).unwrap();
        assert_eq!(load(dir.path()), entries);
        assert!(!path(dir.path()).with_extension("json.partial").exists());
    }

    #[test]
    fn a_garbled_file_is_empty_and_older_files_get_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("wsl")).unwrap();
        std::fs::write(path(dir.path()), "{not json").unwrap();
        assert!(load(dir.path()).is_empty());
        std::fs::write(
            path(dir.path()),
            r#"{"distros":[{"name":"Ubuntu","enabled":true}]}"#,
        )
        .unwrap();
        assert_eq!(
            load(dir.path()),
            vec![Entry {
                name: "Ubuntu".into(),
                enabled: true,
                ..Entry::default()
            }]
        );
    }

    #[test]
    fn free_ports_are_two_different_nonzero_ports() {
        let (a, b) = free_ports().unwrap();
        assert!(a != 0 && b != 0 && a != b);
    }
}
