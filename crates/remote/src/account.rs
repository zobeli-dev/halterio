//! Devices the Halterio account introduces
//! (docs/design/one-connection-model.md §3–4, P1).
//!
//! The edge keeps a directory of the account's device keys. A host mirrors
//! it into its paired-device store ([`crate::PairedDevices::sync_account`])
//! as devices with [`Origin::Account`] and the default scopes of their kind,
//! so a signed-in phone or computer resumes Direct Link with its own key and
//! no QR code. The relay path doesn't change in P1.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::identity::KEY_LEN;
use crate::policy::{Scope, Scopes};

/// How a paired device joined this host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// A QR code or typed code, approved at this host. Rows from before the
    /// account directory are all this.
    #[default]
    Paired,
    /// The account device directory.
    Account,
}

impl Origin {
    pub fn is_paired(&self) -> bool {
        *self == Origin::Paired
    }
}

/// What a directory entry says the device is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    /// A desktop or headless engine.
    Computer,
    Phone,
    /// The web app in one browser profile: a non-extractable WebCrypto key
    /// in its IndexedDB (design §7).
    Browser,
    /// A Cloud computer, as a controller.
    Cloud,
}

impl AccountKind {
    pub fn name(self) -> &'static str {
        match self {
            AccountKind::Computer => "computer",
            AccountKind::Phone => "phone",
            AccountKind::Browser => "browser",
            AccountKind::Cloud => "cloud",
        }
    }

    /// The scopes an account device of this kind gets on a host until the
    /// person there changes them (design §4). Computers keep `terminal`
    /// (mesh, terminals on another computer); phones get `cloud`; browsers
    /// get `workspace` (files, changes) but no shells or Cloud until the
    /// person allows them on a host. A Cloud computer as a controller gets
    /// nothing anywhere (RC-4, F3-10): its entry comes from the edge, and a
    /// Cloud computer never dials another computer (it isn't signed in, so
    /// it has no relay link; Mesh and Cloud sessions go from the desktop to
    /// it). The person can grant it scopes per host. `admin` is never a
    /// default.
    pub fn default_scopes(self) -> Scopes {
        let base = Scopes::phone();
        match self {
            AccountKind::Computer => base.with(Scope::Workspace).with(Scope::Terminal),
            AccountKind::Phone => base.with(Scope::Cloud),
            AccountKind::Browser => base.with(Scope::Workspace),
            AccountKind::Cloud => Scopes::NONE,
        }
    }

    /// The scopes an account device of this kind gets on a Cloud computer.
    /// Phones also get `workspace` there: starting a Cloud session in a
    /// GitHub repo clones it (`CloneRepo`), and a Cloud computer has no
    /// Settings where the person could tick `workspace` for the phone. The
    /// reason phones start without it (a lost phone reading the files of the
    /// person's own computer) doesn't hold on a box that holds only the
    /// account's repos, where `drive` already runs agents with full reach.
    pub fn cloud_computer_scopes(self) -> Scopes {
        match self {
            AccountKind::Phone => self.default_scopes().with(Scope::Workspace),
            _ => self.default_scopes(),
        }
    }
}

/// One device of the directory, as a host uses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountEntry {
    pub id: String,
    pub kind: AccountKind,
    pub name: String,
    pub platform: String,
    pub public_key: [u8; KEY_LEN],
    /// The directory marked it revoked.
    pub revoked: bool,
    /// How many times the id has joined the account (1 the first time). A
    /// device that signed itself out comes back with a higher one, and only
    /// that brings back a row the directory revoked (P5).
    pub admission: u64,
}

impl AccountEntry {
    /// The scopes this entry gets on this host until the person changes
    /// them: its kind's ([`AccountKind::default_scopes`]).
    pub fn default_scopes(&self) -> Scopes {
        self.kind.default_scopes()
    }

    /// [`Self::default_scopes`], or on a Cloud computer
    /// [`AccountKind::cloud_computer_scopes`].
    pub fn default_scopes_on(&self, cloud_computer: bool) -> Scopes {
        if cloud_computer {
            self.kind.cloud_computer_scopes()
        } else {
            self.kind.default_scopes()
        }
    }
}

/// What the account lock lets a host pair while its pinned lock is on (P5,
/// EC-1). The engine sets it from the lock it pinned
/// ([`crate::RemoteHost::set_lock_guard`]); `None` while the lock is off.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockGuard {
    /// Keys of the directory entries the lock approves.
    pub trusted: HashSet<[u8; KEY_LEN]>,
    /// Keys the directory lists that the lock doesn't approve (waiting to
    /// join, or listed by the edge alone).
    pub held: HashSet<[u8; KEY_LEN]>,
}

impl LockGuard {
    /// Whether a code pairing of `key` is refused: a key the lock holds back
    /// never pairs, and on a Cloud computer (`account_only`), where every
    /// pairing is made through the account, neither does any key the lock
    /// doesn't approve.
    pub fn refuses(&self, key: &[u8; KEY_LEN], account_only: bool) -> bool {
        self.held.contains(key) || (account_only && !self.trusted.contains(key))
    }
}

/// What [`crate::PairedDevices::sync_account`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSync {
    /// Devices new on this host.
    pub added: Vec<String>,
    /// Devices the directory revoked: revoked here too, kept in the list.
    pub revoked: Vec<String>,
    /// Devices that left the directory without a revoke (it was reset, or
    /// the entry is gone): dropped from this host, so they can come back.
    pub removed: Vec<String>,
}

impl AccountSync {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.revoked.is_empty() && self.removed.is_empty()
    }

    /// Devices whose live sessions must close.
    pub fn closed(&self) -> impl Iterator<Item = &String> {
        self.revoked.iter().chain(&self.removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_scopes_follow_the_design_table() {
        let names = |kind: AccountKind| -> Vec<&str> {
            kind.default_scopes().iter().map(Scope::name).collect()
        };
        assert_eq!(
            names(AccountKind::Computer),
            ["observe", "drive", "review", "workspace", "terminal"]
        );
        assert_eq!(
            names(AccountKind::Phone),
            ["observe", "drive", "review", "cloud"]
        );
        assert_eq!(
            names(AccountKind::Browser),
            ["observe", "drive", "review", "workspace"]
        );
        assert!(names(AccountKind::Cloud).is_empty());
        for kind in [
            AccountKind::Computer,
            AccountKind::Phone,
            AccountKind::Browser,
            AccountKind::Cloud,
        ] {
            assert!(!kind.default_scopes().contains(Scope::Admin));
        }
    }

    #[test]
    fn phones_get_workspace_on_a_cloud_computer_only() {
        assert!(
            !AccountKind::Phone
                .default_scopes()
                .contains(Scope::Workspace)
        );
        assert_eq!(
            AccountKind::Phone
                .cloud_computer_scopes()
                .iter()
                .map(Scope::name)
                .collect::<Vec<_>>(),
            ["observe", "drive", "review", "workspace", "cloud"]
        );
        for kind in [
            AccountKind::Computer,
            AccountKind::Browser,
            AccountKind::Cloud,
        ] {
            assert_eq!(kind.cloud_computer_scopes(), kind.default_scopes());
        }
        assert!(
            entry(AccountKind::Phone)
                .default_scopes_on(true)
                .contains(Scope::Workspace)
        );
        assert!(
            !entry(AccountKind::Phone)
                .default_scopes_on(false)
                .contains(Scope::Workspace)
        );
    }

    fn entry(kind: AccountKind) -> AccountEntry {
        AccountEntry {
            id: "c".into(),
            kind,
            name: String::new(),
            platform: String::new(),
            public_key: [7; KEY_LEN],
            revoked: false,
            admission: 1,
        }
    }

    /// RC-4, F3-10: a Cloud computer's entry (the edge's word) has no scopes
    /// on any host, the one that paired it included.
    #[test]
    fn a_cloud_entry_has_no_scopes() {
        assert!(entry(AccountKind::Cloud).default_scopes().is_empty());
        assert_eq!(
            entry(AccountKind::Computer).default_scopes(),
            AccountKind::Computer.default_scopes()
        );
    }

    #[test]
    fn the_lock_guard_holds_back_unapproved_keys() {
        let guard = LockGuard {
            trusted: [[1; KEY_LEN]].into(),
            held: [[2; KEY_LEN]].into(),
        };
        assert!(!guard.refuses(&[1; KEY_LEN], true));
        assert!(guard.refuses(&[2; KEY_LEN], false));
        // A key the directory never listed: a QR pairing on a desktop, but
        // not on a Cloud computer.
        assert!(!guard.refuses(&[3; KEY_LEN], false));
        assert!(guard.refuses(&[3; KEY_LEN], true));
    }
}
