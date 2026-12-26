//! Which version the what's-new dialog last covered, kept in
//! `{data_dir}/whats-new-seen` (the version as text), like the tray's
//! `tray-notice-shown` marker: a file of its own, so it survives settings
//! resets and nothing else writes it.
//!
//! Plain `std`, no GPUI.

use std::io;
use std::path::{Path, PathBuf};

use super::changelog::Version;

pub const FILE_NAME: &str = "whats-new-seen";

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// The recorded version, as written (it may not parse).
pub fn read(data_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path(data_dir)).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Record `version` as seen, atomically.
pub fn write(data_dir: &Path, version: &Version) -> io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let path = path(data_dir);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format!("{version}\n"))?;
    std::fs::rename(&tmp, &path)
}

/// What to do at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    /// Show "What's new in <version>"; dismissing it records the version.
    Show(Version),
    /// Record the version now and show nothing.
    Record(Version),
    /// Leave the record as it is.
    Nothing,
}

/// The startup decision for the `running` build.
///
/// - `last_seen`: what [`read`] found.
/// - `existing_install`: this data directory was used before this launch
///   (it has `ui-settings.json`). A build from before the dialog existed
///   left no record, so an existing install without one is an upgrade.
/// - `has_entry`: the changelog has a section for `running`.
///
/// Only a newer version than the one recorded shows the dialog. A
/// downgrade keeps the newer record, so going back up doesn't show it
/// again.
pub fn decide(
    last_seen: Option<&str>,
    existing_install: bool,
    running: &Version,
    has_entry: bool,
) -> Startup {
    let upgraded = match last_seen {
        None if !existing_install => return Startup::Record(running.clone()),
        // No record on an existing install, or one we can't read: an
        // upgrade from a build before the dialog.
        None => true,
        Some(text) => Version::parse(text).is_none_or(|last| running > &last),
    };
    match (upgraded, has_entry) {
        (true, true) => Startup::Show(running.clone()),
        (true, false) => Startup::Record(running.clone()),
        (false, _) => Startup::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn an_upgrade_shows_the_new_version() {
        assert_eq!(
            decide(Some("0.6.0"), true, &v("0.7.0"), true),
            Startup::Show(v("0.7.0"))
        );
    }

    #[test]
    fn an_upgrade_from_a_build_without_the_dialog_shows_it() {
        assert_eq!(
            decide(None, true, &v("0.7.0"), true),
            Startup::Show(v("0.7.0"))
        );
    }

    #[test]
    fn a_fresh_install_records_without_showing() {
        assert_eq!(
            decide(None, false, &v("0.7.0"), true),
            Startup::Record(v("0.7.0"))
        );
    }

    #[test]
    fn the_same_version_shows_nothing() {
        assert_eq!(
            decide(Some("0.7.0"), true, &v("0.7.0"), true),
            Startup::Nothing
        );
    }

    #[test]
    fn a_version_without_an_entry_records_without_showing() {
        assert_eq!(
            decide(Some("0.6.0"), true, &v("0.6.1"), false),
            Startup::Record(v("0.6.1"))
        );
        assert_eq!(
            decide(None, true, &v("0.6.1"), false),
            Startup::Record(v("0.6.1"))
        );
    }

    #[test]
    fn a_downgrade_keeps_the_newer_record() {
        assert_eq!(
            decide(Some("0.7.0"), true, &v("0.6.0"), true),
            Startup::Nothing
        );
        // Back up to the version already seen: still nothing.
        assert_eq!(
            decide(Some("0.7.0"), true, &v("0.7.0"), true),
            Startup::Nothing
        );
    }

    #[test]
    fn an_unreadable_record_counts_as_an_upgrade() {
        assert_eq!(
            decide(Some("garbage"), true, &v("0.7.0"), true),
            Startup::Show(v("0.7.0"))
        );
    }

    #[test]
    fn the_record_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "halterio-whats-new-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert_eq!(read(&dir), None);
        write(&dir, &v("0.7.0")).unwrap();
        assert_eq!(read(&dir).as_deref(), Some("0.7.0"));
        write(&dir, &v("0.7.1")).unwrap();
        assert_eq!(read(&dir).as_deref(), Some("0.7.1"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
