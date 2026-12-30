//! Staying in Local while signed in: `{data_dir}/workspace-choice.json`.
//!
//! A saved sign-in opens the synced workspace on the next engine start
//! ([`crate::Engine::initial_workspace_scope`]). A person who wants their
//! Local sessions back chooses “Open Local” ([`open_local`]), and one who
//! signed in and isn't ready for the switch “Stay in Local”
//! ([`stay_local`]): this file says so, and every later start opens Local,
//! without signing out and with nothing uploaded, until they open the synced
//! workspace. Signing out forgets it, so the next sign-in means what it
//! always did.
//!
//! An engine from before the file ignores it and opens the synced workspace,
//! as it always did.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "workspace-choice.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Workspace {
    Local,
}

#[derive(Debug, Serialize, Deserialize)]
struct Choice {
    open: Workspace,
}

fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Whether the person chose to stay in Local. An unreadable file is no
/// choice.
pub fn stays_local(data_dir: &Path) -> bool {
    std::fs::read(path(data_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Choice>(&bytes).ok())
        .is_some_and(|choice| choice.open == Workspace::Local)
}

/// “Open Local”, back from the synced workspace: [`stay_local`], and what
/// Local had under way back then waits until the person starts it
/// ([`crate::boot_hold`]).
pub fn open_local(data_dir: &Path) -> std::io::Result<()> {
    // A hold the person asked for covers both workspaces, and lasts.
    if crate::boot_hold::kept(data_dir).is_none() {
        crate::boot_hold::keep(data_dir, crate::boot_hold::HoldReason::Local)?;
    }
    stay_local(data_dir)
}

/// “Stay in Local”: every engine start opens Local until [`forget`].
pub fn stay_local(data_dir: &Path) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&Choice {
        open: Workspace::Local,
    })?;
    halterio_rpc::private_fs::write_private_atomic(&path(data_dir), &bytes)
}

/// “Open synced workspace”: a saved sign-in opens it again.
pub fn forget(data_dir: &Path) -> std::io::Result<()> {
    crate::boot_hold::leave_local(data_dir)?;
    signed_out(data_dir)
}

/// [`forget`] for a sign-out, which goes on in Local: what waits there since
/// “Open Local” still waits until the person starts it.
pub(crate) fn signed_out(data_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path(data_dir)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_lasts_until_it_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!stays_local(dir.path()));
        stay_local(dir.path()).unwrap();
        assert!(stays_local(dir.path()));
        assert_eq!(crate::boot_hold::kept(dir.path()), None);
        forget(dir.path()).unwrap();
        assert!(!stays_local(dir.path()));
        // Coming back from the synced workspace also holds what Local had.
        open_local(dir.path()).unwrap();
        assert!(stays_local(dir.path()));
        assert_eq!(
            crate::boot_hold::kept(dir.path()),
            Some(crate::boot_hold::HoldReason::Local)
        );
        forget(dir.path()).unwrap();
        assert_eq!(crate::boot_hold::kept(dir.path()), None);
        forget(dir.path()).expect("nothing to forget is fine");

        // Signing out in Local starts nothing there on the next start.
        open_local(dir.path()).unwrap();
        signed_out(dir.path()).unwrap();
        assert!(!stays_local(dir.path()));
        assert_eq!(
            crate::boot_hold::kept(dir.path()),
            Some(crate::boot_hold::HoldReason::Local)
        );
        // “Restart without resuming” outlasts a visit to Local.
        crate::boot_hold::keep(dir.path(), crate::boot_hold::HoldReason::Asked).unwrap();
        open_local(dir.path()).unwrap();
        forget(dir.path()).unwrap();
        assert_eq!(
            crate::boot_hold::kept(dir.path()),
            Some(crate::boot_hold::HoldReason::Asked)
        );
    }

    #[test]
    fn a_file_nobody_can_read_is_no_choice() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(path(dir.path()), b"{ not json").unwrap();
        assert!(!stays_local(dir.path()));
        // A choice a newer version knows and this one doesn't.
        std::fs::write(path(dir.path()), br#"{"open":"elsewhere"}"#).unwrap();
        assert!(!stays_local(dir.path()));
    }
}
