//! The Computer Use switch and the hidden desktop one, kept across engine
//! restarts.
//!
//! The background engine restarts on every Halterio update (and after a
//! crash), and a switch that silently went off then left agents that relied
//! on it stuck until someone noticed. So the main switch is written to the
//! data directory whenever the user flips it and read back when the engine
//! starts. The clipboard and copied-password switches are not saved: they
//! are off after every restart, as before.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

const FILE: &str = "computer-use.json";

/// The file, once the engine has named its data directory. Until then (unit
/// tests, a service built on its own) nothing is saved.
static PATH: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Saved {
    #[serde(default)]
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) hidden_desktop: bool,
}

/// One change at a time: each reads the file and writes it back.
static CHANGING: Mutex<()> = Mutex::new(());

/// Save in `data_dir` from now on. False if a directory was already bound.
pub(super) fn bind(data_dir: &Path) -> bool {
    PATH.set(data_dir.join(FILE)).is_ok()
}

/// The file, if a directory is bound: what tells one Halterio from another.
#[cfg(windows)]
pub(super) fn path() -> Option<&'static Path> {
    PATH.get().map(PathBuf::as_path)
}

/// The switches as the user left them. Nothing bound, or a missing or
/// unreadable file, means off.
pub(super) fn load() -> Saved {
    PATH.get().map(|path| read(path)).unwrap_or_default()
}

/// Record a switch, if a directory is bound.
pub(super) fn store(change: impl FnOnce(&mut Saved)) {
    if let Some(path) = PATH.get() {
        update(path, change);
    }
}

fn update(path: &Path, change: impl FnOnce(&mut Saved)) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let mut saved = read(path);
    change(&mut saved);
    write(path, &saved);
}

fn read(path: &Path) -> Saved {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// A failure is logged, not returned: the switch itself has already changed
/// for this run.
fn write(path: &Path, saved: &Saved) {
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec(saved).map_err(std::io::Error::other)?;
        let temp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        std::fs::write(&temp, bytes)?;
        std::fs::rename(&temp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temp);
        })
    })();
    if let Err(error) = result {
        tracing::warn!(%error, path = %path.display(), "computer use: saving the switch failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_round_trips_and_defaults_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(!read(&path).enabled, "no file is off");
        update(&path, |saved| saved.enabled = true);
        assert!(read(&path).enabled);
        update(&path, |saved| saved.enabled = false);
        assert!(!read(&path).enabled);
        std::fs::write(&path, b"not json").unwrap();
        assert_eq!(read(&path), Saved::default(), "a damaged file is off");
    }

    #[test]
    fn one_switch_leaves_the_other_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        // What a version without the hidden desktop wrote.
        std::fs::write(&path, br#"{"enabled":true}"#).unwrap();
        assert!(!read(&path).hidden_desktop);
        update(&path, |saved| saved.hidden_desktop = true);
        update(&path, |saved| saved.enabled = false);
        assert_eq!(
            read(&path),
            Saved {
                enabled: false,
                hidden_desktop: true
            }
        );
    }
}
