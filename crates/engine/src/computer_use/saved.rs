//! The Computer Use switch, kept across engine restarts.
//!
//! The background engine restarts on every Halterio update (and after a
//! crash), and a switch that silently went off then left agents that relied
//! on it stuck until someone noticed. So the main switch is written to the
//! data directory whenever the user flips it and read back when the engine
//! starts. The clipboard and copied-password switches are not saved: they
//! are off after every restart, as before.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const FILE: &str = "computer-use.json";

/// The file, once the engine has named its data directory. Until then (unit
/// tests, a service built on its own) nothing is saved.
static PATH: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    enabled: bool,
}

/// Save in `data_dir` from now on. False if a directory was already bound.
pub(super) fn bind(data_dir: &Path) -> bool {
    PATH.set(data_dir.join(FILE)).is_ok()
}

/// Whether the user left Computer Use on. Nothing bound, or a missing or
/// unreadable file, means off.
pub(super) fn load() -> bool {
    PATH.get().is_some_and(|path| read(path))
}

/// Record the switch, if a directory is bound.
pub(super) fn store(enabled: bool) {
    if let Some(path) = PATH.get() {
        write(path, enabled);
    }
}

fn read(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Saved>(&text).ok())
        .is_some_and(|saved| saved.enabled)
}

/// A failure is logged, not returned: the switch itself has already changed
/// for this run.
fn write(path: &Path, enabled: bool) {
    let result = (|| -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec(&Saved { enabled }).map_err(std::io::Error::other)?;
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
        assert!(!read(&path), "no file is off");
        write(&path, true);
        assert!(read(&path));
        write(&path, false);
        assert!(!read(&path));
        std::fs::write(&path, b"not json").unwrap();
        assert!(!read(&path), "a damaged file is off");
    }
}
