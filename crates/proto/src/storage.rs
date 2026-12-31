//! Settings → Storage (IM25): what Halterio keeps on one computer, and the
//! cleanup it offers. `GetStorageUsage` measures on demand, on the computer
//! itself (device-addressable, never at start); `CleanUpStorage` removes what
//! the measurement offered and nothing else, re-checking each item first.
//!
//! What cleanup removes, and only when asked:
//! - worktrees of settled sessions, and Halterio's worktrees whose session is
//!   gone for good, through the same guards as `RemoveChatWorktree` without
//!   `force` (a worktree with uncommitted changes or commits on no other
//!   branch is listed with the reason and kept);
//! - run journals of sessions that no longer exist;
//! - abandoned upload staging (the uploads sweep's own rule);
//! - agent installs of Halterio's own that nothing runs any more;
//! - free pages in the session database (its own VACUUM thresholds).
//!
//! Uploads themselves are shared files, not per session: shown as a total,
//! never removed here. Agents' own session files (`~/.claude`, `~/.codex`)
//! are shown and left alone: Halterio doesn't manage them.

use serde::{Deserialize, Serialize};

/// One measured place on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizedPath {
    pub path: String,
    pub bytes: u64,
    #[serde(default)]
    pub files: u64,
}

/// Something a cleanup would remove, measured: how many and how much.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleanable {
    pub count: u64,
    pub bytes: u64,
}

impl Cleanable {
    pub fn is_empty(&self) -> bool {
        self.count == 0 && self.bytes == 0
    }
}

/// Whose a worktree is, as far as this computer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorktreeOwner {
    /// A session that isn't settled works in it.
    Active,
    /// Only settled sessions work in it.
    Settled,
    /// Its session is in Recently deleted: kept, so Restore brings it back
    /// whole.
    RecentlyDeleted,
    /// Its session was in Recently deleted on this computer and is now
    /// removed for good.
    Gone,
    /// Found in the worktree folder, but no session here knows it: it may
    /// belong to another Halterio on this computer (another profile, a Dev
    /// app). Never offered. Also a later version's kind.
    #[serde(other)]
    Unknown,
}

/// One linked worktree on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeUsage {
    pub path: String,
    pub bytes: u64,
    pub owner: WorktreeOwner,
    /// The session it belongs to (for `Gone`, the one removed; for
    /// `Unknown`, none).
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    /// Why a cleanup keeps it, for a settled or gone one: the
    /// `RemoveChatWorktree` refusal, or why it couldn't be checked.
    #[serde(default)]
    pub kept: Option<String>,
}

impl WorktreeUsage {
    /// Whether a cleanup removes it.
    pub fn removable(&self) -> bool {
        matches!(self.owner, WorktreeOwner::Settled | WorktreeOwner::Gone) && self.kept.is_none()
    }
}

/// An agent's own session files, which Halterio reads but doesn't manage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentFiles {
    /// "Claude Code", "Codex".
    pub agent: String,
    #[serde(flatten)]
    pub size: SizedPath,
}

/// `GetStorageUsage`: one computer's storage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    /// When it was measured, epoch ms.
    pub measured_at_ms: i64,
    /// The session database (messages, the synced registry), with its WAL.
    pub database: SizedPath,
    /// Free pages a reclaim would give back (0 below its thresholds).
    #[serde(default)]
    pub database_reclaimable: u64,
    /// Run journals, one per session that ran here.
    pub journals: SizedPath,
    /// Journals of sessions that no longer exist.
    #[serde(default)]
    pub orphan_journals: Cleanable,
    /// Attachments sessions sent or agents made.
    pub uploads: SizedPath,
    /// Upload staging abandoned mid-transfer.
    #[serde(default)]
    pub upload_staging: Cleanable,
    /// The engine's and the app's logs.
    pub logs: SizedPath,
    /// The agents and tools Halterio installed itself. An older engine doesn't
    /// send it (an empty path).
    #[serde(default)]
    pub agent_installs: SizedPath,
    /// Replaced versions in there, and npm's download cache.
    #[serde(default)]
    pub unused_installs: Cleanable,
    #[serde(default)]
    pub worktrees: Vec<WorktreeUsage>,
    #[serde(default)]
    pub agent_files: Vec<AgentFiles>,
    /// `false` until this computer has the account's latest sessions: until
    /// then a session from another device may look gone, so nothing gone is
    /// offered.
    #[serde(default = "yes")]
    pub in_sync: bool,
}

fn yes() -> bool {
    true
}

impl StorageUsage {
    /// What a cleanup with everything selected would remove.
    pub fn cleanup_request(&self) -> CleanupRequest {
        CleanupRequest {
            worktrees: self
                .worktrees
                .iter()
                .filter(|w| w.removable())
                .map(|w| w.path.clone())
                .collect(),
            journals: !self.orphan_journals.is_empty(),
            upload_staging: !self.upload_staging.is_empty(),
            database: self.database_reclaimable > 0,
            unused_installs: !self.unused_installs.is_empty(),
        }
    }

    /// Bytes [`Self::cleanup_request`] would give back, about.
    pub fn cleanable_bytes(&self) -> u64 {
        let worktrees: u64 = self
            .worktrees
            .iter()
            .filter(|w| w.removable())
            .map(|w| w.bytes)
            .sum();
        worktrees
            + self.orphan_journals.bytes
            + self.upload_staging.bytes
            + self.database_reclaimable
            + self.unused_installs.bytes
    }
}

/// `CleanUpStorage` params: what the person confirmed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupRequest {
    /// Worktree paths, each re-checked before removal.
    #[serde(default)]
    pub worktrees: Vec<String>,
    #[serde(default)]
    pub journals: bool,
    #[serde(default)]
    pub upload_staging: bool,
    #[serde(default)]
    pub database: bool,
    #[serde(default)]
    pub unused_installs: bool,
}

impl CleanupRequest {
    pub fn is_empty(&self) -> bool {
        self.worktrees.is_empty()
            && !self.journals
            && !self.upload_staging
            && !self.database
            && !self.unused_installs
    }
}

/// A worktree a cleanup kept, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptWorktree {
    pub path: String,
    pub reason: String,
}

/// `CleanUpStorage`'s answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    #[serde(default)]
    pub removed_worktrees: Vec<String>,
    #[serde(default)]
    pub kept_worktrees: Vec<KeptWorktree>,
    #[serde(default)]
    pub removed_journals: u64,
    /// What it gave back, about.
    #[serde(default)]
    pub freed_bytes: u64,
}

/// "1.4 GB", "820 KB", "12 bytes": decimal units, as Finder and Explorer's
/// size columns read.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return match bytes {
            1 => "1 byte".into(),
            n => format!("{n} bytes"),
        };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(owner: WorktreeOwner, kept: Option<&str>, bytes: u64) -> WorktreeUsage {
        WorktreeUsage {
            path: format!("/w/{owner:?}-{bytes}"),
            bytes,
            owner,
            session_id: None,
            title: None,
            branch: None,
            kept: kept.map(str::to_owned),
        }
    }

    #[test]
    fn only_settled_or_gone_worktrees_nothing_keeps_are_removable() {
        assert!(worktree(WorktreeOwner::Settled, None, 1).removable());
        assert!(worktree(WorktreeOwner::Gone, None, 1).removable());
        assert!(!worktree(WorktreeOwner::Settled, Some("dirty"), 1).removable());
        assert!(!worktree(WorktreeOwner::Active, None, 1).removable());
        assert!(!worktree(WorktreeOwner::RecentlyDeleted, None, 1).removable());
        assert!(!worktree(WorktreeOwner::Unknown, None, 1).removable());
    }

    #[test]
    fn the_cleanup_request_names_only_what_would_go() {
        let usage = StorageUsage {
            worktrees: vec![
                worktree(WorktreeOwner::Settled, None, 10),
                worktree(WorktreeOwner::Settled, Some("dirty"), 20),
                worktree(WorktreeOwner::Active, None, 40),
                worktree(WorktreeOwner::Gone, None, 80),
            ],
            orphan_journals: Cleanable { count: 2, bytes: 5 },
            database_reclaimable: 100,
            unused_installs: Cleanable { count: 1, bytes: 7 },
            ..Default::default()
        };
        let request = usage.cleanup_request();
        assert_eq!(request.worktrees, ["/w/Settled-10", "/w/Gone-80"]);
        assert!(request.journals);
        assert!(!request.upload_staging);
        assert!(request.database && request.unused_installs);
        assert_eq!(usage.cleanable_bytes(), 10 + 80 + 5 + 100 + 7);
        assert!(StorageUsage::default().cleanup_request().is_empty());
    }

    #[test]
    fn an_unknown_owner_from_a_later_version_reads() {
        let row: WorktreeUsage = serde_json::from_value(serde_json::json!({
            "path": "/w", "bytes": 1, "owner": "somethingNew"
        }))
        .unwrap();
        assert_eq!(row.owner, WorktreeOwner::Unknown);
        assert!(!row.removable());
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(format_bytes(0), "0 bytes");
        assert_eq!(format_bytes(1), "1 byte");
        assert_eq!(format_bytes(999), "999 bytes");
        assert_eq!(format_bytes(1_000), "1.0 KB");
        assert_eq!(format_bytes(820_400), "820 KB");
        assert_eq!(format_bytes(1_400_000_000), "1.4 GB");
        assert_eq!(format_bytes(999_960), "1.0 MB");
        assert_eq!(format_bytes(12_345_678), "12.3 MB");
    }
}
