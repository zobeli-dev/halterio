//! What Halterio's own agent installs (`~/.halterio/adapters`) hold that nothing
//! runs any more, for Settings → Storage (docs/design/storage.md):
//!
//! - an npm package's versions older than the one this build pins (an update
//!   installs the new one beside it);
//! - Antigravity runtimes a newer CLI replaced;
//! - npm's download cache, which only an install reads;
//! - installs and removals cut off midway, once a day old.
//!
//! Anything else in the folder is left out: another Halterio on this
//! computer may share it. A version that is running is never removed.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::adapter_install::{NpmPin, adapters_root, install_lock};
use crate::npm_tools::NpmTool;

const NPM_CACHE: &str = ".npm-cache";
/// An install times out after ten minutes; a day is well past any.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);

/// Where Halterio installs agents.
pub fn folder() -> Option<PathBuf> {
    adapters_root()
}

/// Every folder nothing runs any more. `tools` are the npm tools the caller
/// runs besides the agents. Blocking.
pub fn list(tools: &[NpmTool]) -> Vec<PathBuf> {
    let Some(root) = adapters_root() else {
        return Vec::new();
    };
    let pins: Vec<NpmPin> = [crate::cursor::CURSOR_SDK_PIN, crate::acp::GROK_PIN]
        .map(NpmPin::parse)
        .into_iter()
        .chain(tools.iter().map(NpmTool::pin))
        .collect();
    let mut found = list_in(&root, &pins, SystemTime::now());
    found.extend(crate::acp::superseded_antigravity_folders());
    found
}

fn list_in(root: &Path, pins: &[NpmPin], now: SystemTime) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for pin in pins {
        let Ok(current) = semver::Version::parse(pin.version) else {
            continue;
        };
        for (name, path) in folders(&root.join(pin.dir_name())) {
            if semver::Version::parse(&name).is_ok_and(|version| version < current) {
                found.push(path);
            }
        }
    }
    let mut installing = false;
    for (name, path) in folders(root) {
        if !name.starts_with(".tmp-") && !name.starts_with(".trash-") {
            continue;
        }
        let abandoned = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age >= ABANDONED));
        if abandoned {
            found.push(path);
        } else {
            installing = true;
        }
    }
    let cache = root.join(NPM_CACHE);
    if !installing && cache.is_dir() {
        found.push(cache);
    }
    found.sort();
    found
}

fn folders(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        // Not through a symlink: whatever is there isn't Halterio's install.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .collect()
}

/// Remove what [`list`] finds now, but for what is running. Returns the
/// folders removed. Waits for an install of this process to finish. Blocking.
pub fn remove(tools: &[NpmTool]) -> Vec<PathBuf> {
    let _guard = install_lock().blocking_lock();
    let Some((root, running)) = adapters_root().zip(crate::acp::running_command_lines()) else {
        return Vec::new();
    };
    let mut found = list(tools);
    found.retain(|dir| remove_idle(&root, dir, &running));
    found
}

/// Remove `dir`, an install under `root`, unless one of the `running` command
/// lines names a file in it.
pub(crate) fn remove_idle(root: &Path, dir: &Path, running: &[String]) -> bool {
    let prefixes = crate::acp::install_path_prefixes(dir);
    if running.iter().any(|line| {
        let line = crate::acp::comparable_path(line);
        prefixes.iter().any(|prefix| line.contains(prefix))
    }) {
        return false;
    }
    // windows also refuses to rename a directory holding a running
    // image, which covers processes the scan could not open.
    let trash = root.join(format!(".trash-{}", uuid::Uuid::new_v4()));
    if std::fs::rename(dir, &trash).is_err() {
        return false;
    }
    if let Err(error) = std::fs::remove_dir_all(&trash) {
        tracing::warn!(%error, dir = %dir.display(), "could not remove an unused agent install");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: NpmPin = NpmPin {
        name: "@cursor/sdk",
        version: "1.0.40",
    };

    fn install(root: &Path, path: &str) -> PathBuf {
        let dir = root.join(path);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), "x").unwrap();
        dir
    }

    #[test]
    fn only_older_versions_of_known_packages_and_leftovers_are_unused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let old = install(root, "cursor__sdk/1.0.32");
        let cache = install(root, ".npm-cache");
        for used in [
            "cursor__sdk/1.0.40",
            // A newer Halterio's on this computer.
            "cursor__sdk/1.0.41",
            "cursor__sdk/not-a-version",
            "someone-elses/0.0.1",
        ] {
            install(root, used);
        }
        assert_eq!(
            list_in(root, &[PIN], SystemTime::now()),
            [cache.clone(), old.clone()]
        );
        // An install under way reads the cache; a day later it's a leftover.
        let partial = install(root, ".tmp-cursor__sdk-1.0.42-99");
        assert_eq!(
            list_in(root, &[PIN], SystemTime::now()),
            std::slice::from_ref(&old)
        );
        let tomorrow = SystemTime::now() + ABANDONED + Duration::from_secs(60);
        assert_eq!(list_in(root, &[PIN], tomorrow), [cache, partial, old]);
        assert!(list_in(&root.join("nowhere"), &[PIN], tomorrow).is_empty());
    }

    #[test]
    fn a_running_install_stays() {
        let dir = tempfile::tempdir().unwrap();
        let old = install(dir.path(), "cursor__sdk/1.0.32");
        let running = [format!("node {}", old.join("shim.mjs").display())];
        assert!(!remove_idle(dir.path(), &old, &running));
        assert!(old.exists());
        // Another version whose name starts the same isn't this one.
        let other = [format!("node {}9/shim.mjs", old.display())];
        assert!(remove_idle(dir.path(), &old, &other));
        assert!(!old.exists());
        let left: Vec<_> = folders(dir.path())
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(left, ["cursor__sdk"]);
    }
}
