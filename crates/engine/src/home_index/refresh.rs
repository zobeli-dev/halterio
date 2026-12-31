//! Keeping the home index current without walking home every minute (DAN-152).
//!
//! A walk reads every folder under home, so the next one waits [`interval`]: longer after a
//! slow walk, and longer each time nothing had changed. New files are found before that in two
//! ways. Once a minute while the index is used, the folders near the top are checked for a
//! newer modification time, and those that have one are listed again ([`HomeIndex::look_again`]).
//! And a search that finds nothing asks for a walk of its own, after [`miss_interval`].

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use super::{HomeIndex, HomePath, depth, walker};

/// How often the folders near the top are checked while the index is used.
pub(crate) const LOOK: Duration = Duration::from_secs(60);
/// How deep these are, home itself at 0 (`~/dev/app/src` is 3), and how many at most.
const LOOK_DEPTH: usize = 3;
const LOOK_FOLDERS: usize = 2_000;
/// Paths one look adds at most.
const ADDED_MAX: usize = 5_000;
/// How far below a new folder it lists.
const NEW_FOLDER_DEPTH: usize = 3;

const REFRESH_MIN: Duration = Duration::from_secs(10 * 60);
const REFRESH_MAX: Duration = Duration::from_secs(60 * 60);

/// How long after a walk that took `scan` the next one is due, when the last `unchanged` walks
/// found what the one before them had.
pub(crate) fn interval(scan: Duration, unchanged: u32) -> Duration {
    (scan * 120)
        .max(REFRESH_MIN)
        .saturating_mul(1 << unchanged.min(3))
        .min(REFRESH_MAX)
}

/// The same for a search that found nothing: about 1% of the time spent walking.
pub(crate) fn miss_interval(scan: Duration) -> Duration {
    (scan * 100).clamp(2 * LOOK, REFRESH_MAX)
}

/// What the last look near the top found that the walk hadn't.
#[derive(Default)]
pub(crate) struct Look {
    pub at: Option<Instant>,
    pub added: std::sync::Arc<Vec<HomePath>>,
}

impl HomeIndex {
    /// Paths near the top that appeared since the walk.
    pub(crate) fn look_again(&self) -> Vec<HomePath> {
        // Two seconds: the coarsest modification times (FAT's).
        let since = self
            .walked
            .checked_sub(Duration::from_secs(2))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut folders: Vec<&str> = self
            .entries
            .iter()
            .filter(|entry| entry.is_dir && depth(&entry.path) < LOOK_DEPTH)
            .map(|entry| entry.path.as_str())
            .collect();
        folders.sort_by_key(|path| depth(path));
        folders.truncate(LOOK_FOLDERS);
        folders.insert(0, "");
        folders.retain(|path| changed_since(&self.root.join(path), since));
        if folders.is_empty() {
            return Vec::new();
        }
        let listed: HashSet<&str> = folders.iter().copied().collect();
        let known: HashSet<&str> = self
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .filter(|path| listed.contains(parent(path)))
            .collect();
        let mut added = Vec::new();
        for folder in folders {
            let mut new_folders = Vec::new();
            for entry in self.list(&self.root.join(folder), 1) {
                if added.len() >= ADDED_MAX {
                    return added;
                }
                if !known.contains(entry.path.as_str()) {
                    if entry.is_dir {
                        new_folders.push(entry.path.clone());
                    }
                    added.push(entry);
                }
            }
            for new in new_folders {
                let room = ADDED_MAX.saturating_sub(added.len());
                added.extend(self.list(&self.root.join(new), NEW_FOLDER_DEPTH).take(room));
            }
        }
        added
    }

    fn list(&self, folder: &Path, levels: usize) -> impl Iterator<Item = HomePath> {
        // `parents`: the ignore files above this folder count here too.
        walker(folder, &self.root)
            .max_depth(Some(levels))
            .parents(true)
            .build()
            .filter_map(Result::ok)
            .filter(|entry| entry.depth() > 0)
            .filter_map(|entry| HomePath::new(&entry, &self.root))
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn changed_since(folder: &Path, since: SystemTime) -> bool {
    std::fs::symlink_metadata(folder)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified >= since)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    #[test]
    fn a_walk_is_due_later_after_a_slow_one_and_while_nothing_changes() {
        let seconds = Duration::from_secs;
        assert_eq!(interval(seconds(1), 0), seconds(600));
        assert_eq!(interval(seconds(16), 0), seconds(1920));
        assert_eq!(interval(seconds(1), 1), seconds(1200));
        assert_eq!(interval(seconds(1), 9), seconds(3600));
        assert_eq!(miss_interval(seconds(0)), seconds(120));
        assert_eq!(miss_interval(seconds(4)), seconds(400));
    }

    #[test]
    fn a_look_finds_what_appeared_near_the_top() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("dev/app/src/deep/deeper")).unwrap();
        std::fs::write(root.join("dev/app/old.md"), b"").unwrap();
        let mut index = HomeIndex::build(&root, &AtomicBool::new(false));
        // The folders above count as untouched since the walk.
        index.walked = SystemTime::now() + Duration::from_secs(2);
        assert!(index.look_again().is_empty());

        index.walked = SystemTime::now();
        for folder in ["", "dev", "dev/app", "dev/app/src"] {
            std::fs::write(root.join(folder).join("new.md"), b"").unwrap();
        }
        std::fs::create_dir_all(root.join("dev/clone/src")).unwrap();
        std::fs::write(root.join("dev/clone/src/main.rs"), b"").unwrap();
        std::fs::create_dir_all(root.join("Library")).unwrap();
        let mut added: Vec<String> = index
            .look_again()
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        added.sort();
        assert_eq!(
            added,
            [
                "dev/app/new.md",
                "dev/app/src/new.md",
                "dev/clone",
                "dev/clone/src",
                "dev/clone/src/main.rs",
                "dev/new.md",
                "new.md",
            ]
        );
    }
}
