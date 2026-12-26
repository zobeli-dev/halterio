//! "Viewed" marks for the Changes pane (IM16). A mark is a file's diff
//! fingerprint, kept per checkout and diff scope: while the file's diff still
//! hashes to the stored fingerprint the file counts as viewed and starts
//! collapsed. When its diff changes the fingerprint no longer matches and the
//! mark clears itself. Marks live on this device only, in
//! `{data_dir}/diff-viewed.json`; they are never synced or sent to GitHub.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, Global, Task};
use serde::{Deserialize, Serialize};

use super::{FileDiff, FileStatus, LineKind};

const FILE_NAME: &str = "diff-viewed.json";
/// How many checkout scopes keep marks; the least recently used go first.
const MAX_SCOPES: usize = 200;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

/// A stable hash of what a reviewer reads in one file's diff: status, paths,
/// notices and every line's kind and text. Line numbers are left out, so a
/// hunk that only moved because lines above it changed keeps its mark.
pub(crate) fn file_fingerprint(file: &FileDiff) -> String {
    let mut hash = Fnv::new();
    hash.write(file.path.as_bytes());
    hash.sep();
    hash.write(file.old_path.as_deref().unwrap_or("").as_bytes());
    hash.sep();
    hash.write(match file.status {
        FileStatus::Added => b"A",
        FileStatus::Deleted => b"D",
        FileStatus::Modified => b"M",
        FileStatus::Renamed => b"R",
    });
    hash.write(if file.binary { b"b" } else { b"t" });
    for notice in &file.notices {
        hash.sep();
        hash.write(notice.as_bytes());
    }
    for hunk in &file.hunks {
        hash.write(b"\x1e");
        for line in &hunk.lines {
            hash.write(match line.kind {
                LineKind::Context => b" ",
                LineKind::Add => b"+",
                LineKind::Del => b"-",
                LineKind::Meta => b"\\",
            });
            hash.write(line.text.as_bytes());
            hash.sep();
        }
    }
    format!("{:016x}", hash.0)
}

/// 64-bit FNV-1a: stable across Rust versions, unlike `DefaultHasher`, which
/// matters because fingerprints are written to disk.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn sep(&mut self) {
        self.write(&[0]);
    }
}

/// The key one diff's marks are stored under: the checkout (device and git
/// directory, see `Repos::checkout_identity`) and what it is diffed against.
pub(crate) fn scope_key(checkout_id: &str, scope: &str) -> String {
    format!("{checkout_id}\u{1f}{scope}")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScopeMarks {
    /// Bumped on every change; picks which scopes to drop past [`MAX_SCOPES`].
    touched: u64,
    /// Path → fingerprint of the diff that was marked viewed.
    files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewedMarks {
    #[serde(default)]
    clock: u64,
    #[serde(default)]
    scopes: BTreeMap<String, ScopeMarks>,
}

impl ViewedMarks {
    /// Whether any file of `scope` is marked.
    pub(crate) fn has_scope(&self, scope: &str) -> bool {
        self.scopes.contains_key(scope)
    }

    pub(crate) fn is_viewed(&self, scope: &str, path: &str, fingerprint: &str) -> bool {
        self.scopes
            .get(scope)
            .and_then(|marks| marks.files.get(path))
            .is_some_and(|stored| stored == fingerprint)
    }

    /// Mark or unmark one file. Returns whether anything changed.
    pub(crate) fn set(&mut self, scope: &str, path: &str, fingerprint: &str, viewed: bool) -> bool {
        if viewed {
            if self.is_viewed(scope, path, fingerprint) {
                return false;
            }
            self.clock += 1;
            let marks = self.scopes.entry(scope.to_string()).or_default();
            marks.touched = self.clock;
            marks
                .files
                .insert(path.to_string(), fingerprint.to_string());
            self.evict();
            true
        } else {
            let Some(marks) = self.scopes.get_mut(scope) else {
                return false;
            };
            if marks.files.remove(path).is_none() {
                return false;
            }
            if marks.files.is_empty() {
                self.scopes.remove(scope);
            }
            true
        }
    }

    /// Clear the marks of files whose diff changed. `current` is every file
    /// in the newly parsed diff with its fingerprint. When `complete` is
    /// false (a truncated patch), files missing from `current` keep their
    /// marks: they may simply lie past the cut. Returns whether anything
    /// changed.
    pub(crate) fn reconcile<'a>(
        &mut self,
        scope: &str,
        current: impl IntoIterator<Item = (&'a str, &'a str)>,
        complete: bool,
    ) -> bool {
        let Some(marks) = self.scopes.get_mut(scope) else {
            return false;
        };
        let current: BTreeMap<&str, &str> = current.into_iter().collect();
        let before = marks.files.len();
        marks
            .files
            .retain(|path, stored| match current.get(path.as_str()) {
                Some(fingerprint) => stored == fingerprint,
                None => !complete,
            });
        let changed = marks.files.len() != before;
        if marks.files.is_empty() {
            self.scopes.remove(scope);
        }
        changed
    }

    /// How many of `files` are viewed.
    pub(crate) fn count<'a>(
        &self,
        scope: &str,
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> usize {
        let Some(marks) = self.scopes.get(scope) else {
            return 0;
        };
        files
            .into_iter()
            .filter(|(path, fingerprint)| {
                marks
                    .files
                    .get(*path)
                    .is_some_and(|stored| stored == fingerprint)
            })
            .count()
    }

    fn evict(&mut self) {
        while self.scopes.len() > MAX_SCOPES {
            let oldest = self
                .scopes
                .iter()
                .min_by_key(|(_, marks)| marks.touched)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => self.scopes.remove(&key),
                None => break,
            };
        }
    }

    pub(crate) fn load(data_dir: &Path) -> Self {
        std::fs::read(path(data_dir))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Written aside and renamed, so a crash never leaves half a file.
    pub(crate) fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let target = path(data_dir);
        let partial = target.with_extension("json.partial");
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        std::fs::write(&partial, bytes)?;
        std::fs::rename(&partial, &target)
    }
}

pub(crate) fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

/// The app's marks, loaded on first use from the settings data directory.
/// Without one (tests, fixtures) they stay in memory.
struct ViewedStore {
    marks: ViewedMarks,
    data_dir: Option<PathBuf>,
    save_task: Option<Task<()>>,
}

impl Global for ViewedStore {}

fn store(cx: &mut App) -> &mut ViewedStore {
    if !cx.has_global::<ViewedStore>() {
        let data_dir = crate::settings::data_dir(cx);
        let marks = data_dir
            .as_deref()
            .map(ViewedMarks::load)
            .unwrap_or_default();
        cx.set_global(ViewedStore {
            marks,
            data_dir,
            save_task: None,
        });
    }
    cx.global_mut::<ViewedStore>()
}

/// Read the marks.
pub(crate) fn read<R>(cx: &mut App, read: impl FnOnce(&ViewedMarks) -> R) -> R {
    read(&store(cx).marks)
}

/// Change the marks; a change is saved shortly after.
pub(crate) fn update(cx: &mut App, change: impl FnOnce(&mut ViewedMarks) -> bool) -> bool {
    let changed = change(&mut store(cx).marks);
    if changed {
        schedule_save(cx);
    }
    changed
}

fn schedule_save(cx: &mut App) {
    if store(cx).data_dir.is_none() {
        return;
    }
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DEBOUNCE).await;
        let Some((marks, dir)) = cx.update(|cx| {
            let store = cx.global::<ViewedStore>();
            store.data_dir.clone().map(|dir| (store.marks.clone(), dir))
        }) else {
            return;
        };
        let saved = cx
            .background_executor()
            .spawn(async move { marks.save(&dir) })
            .await;
        if let Err(err) = saved {
            tracing::warn!(error = %err, "couldn’t save viewed diff marks");
        }
    });
    store(cx).save_task = Some(task);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::parse_patch;

    const TWO_FILES: &str = "\
diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1,2 +1,2 @@
 keep
-old
+new
diff --git a/b.rs b/b.rs
--- a/b.rs
+++ b/b.rs
@@ -1 +1 @@
-x
+y
";

    fn fingerprints(patch: &str) -> Vec<(String, String)> {
        parse_patch(patch)
            .iter()
            .map(|file| (file.path.clone(), file_fingerprint(file)))
            .collect()
    }

    fn pairs(list: &[(String, String)]) -> Vec<(&str, &str)> {
        list.iter()
            .map(|(path, fp)| (path.as_str(), fp.as_str()))
            .collect()
    }

    #[test]
    fn a_mark_clears_when_its_file_changes_and_survives_when_another_does() {
        let scope = scope_key("checkout", "wt");
        let before = fingerprints(TWO_FILES);
        let mut marks = ViewedMarks::default();
        assert!(marks.set(&scope, "a.rs", &before[0].1, true));
        assert!(marks.set(&scope, "b.rs", &before[1].1, true));

        // b.rs changes; a.rs is untouched.
        let after = fingerprints(&TWO_FILES.replace("+y", "+z"));
        assert_eq!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        assert!(marks.reconcile(&scope, pairs(&after), true));
        assert!(marks.is_viewed(&scope, "a.rs", &after[0].1));
        assert!(!marks.is_viewed(&scope, "b.rs", &after[1].1));
        assert_eq!(marks.count(&scope, pairs(&after)), 1);

        // Changing back does not bring the cleared mark back.
        assert!(!marks.reconcile(&scope, pairs(&before), true));
        assert!(!marks.is_viewed(&scope, "b.rs", &before[1].1));
    }

    #[test]
    fn a_moved_hunk_keeps_its_mark_but_a_changed_line_does_not() {
        let base = fingerprints(TWO_FILES);
        let moved = fingerprints(&TWO_FILES.replace("@@ -1,2 +1,2 @@", "@@ -40,2 +41,2 @@"));
        assert_eq!(base[0].1, moved[0].1);
        let edited = fingerprints(&TWO_FILES.replace(" keep", " kept"));
        assert_ne!(base[0].1, edited[0].1);
    }

    #[test]
    fn files_gone_from_a_complete_diff_lose_their_marks_but_not_from_a_truncated_one() {
        let scope = scope_key("checkout", "wt");
        let all = fingerprints(TWO_FILES);
        let mut marks = ViewedMarks::default();
        marks.set(&scope, "a.rs", &all[0].1, true);
        marks.set(&scope, "b.rs", &all[1].1, true);
        let only_a = vec![all[0].clone()];
        assert!(!marks.reconcile(&scope, pairs(&only_a), false));
        assert!(marks.is_viewed(&scope, "b.rs", &all[1].1));
        assert!(marks.reconcile(&scope, pairs(&only_a), true));
        assert!(!marks.is_viewed(&scope, "b.rs", &all[1].1));
        assert!(marks.is_viewed(&scope, "a.rs", &all[0].1));
    }

    #[test]
    fn marks_are_kept_per_checkout_and_scope() {
        let fp = fingerprints(TWO_FILES)[0].1.clone();
        let mut marks = ViewedMarks::default();
        marks.set(&scope_key("one", "wt"), "a.rs", &fp, true);
        assert!(marks.is_viewed(&scope_key("one", "wt"), "a.rs", &fp));
        assert!(!marks.is_viewed(&scope_key("two", "wt"), "a.rs", &fp));
        assert!(!marks.is_viewed(&scope_key("one", "br:main"), "a.rs", &fp));
        // Clearing one checkout's mark leaves the others.
        marks.set(&scope_key("two", "wt"), "a.rs", &fp, true);
        assert!(marks.set(&scope_key("one", "wt"), "a.rs", &fp, false));
        assert!(marks.is_viewed(&scope_key("two", "wt"), "a.rs", &fp));
    }

    #[test]
    fn marks_survive_a_restart_through_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let fp = fingerprints(TWO_FILES)[0].1.clone();
        let mut marks = ViewedMarks::default();
        marks.set(&scope_key("one", "wt"), "a.rs", &fp, true);
        marks.set(&scope_key("two", "turn"), "a.rs", &fp, true);
        marks.save(dir.path()).unwrap();
        let loaded = ViewedMarks::load(dir.path());
        assert_eq!(loaded, marks);
        assert!(loaded.is_viewed(&scope_key("one", "wt"), "a.rs", &fp));
        assert!(!loaded.is_viewed(&scope_key("three", "wt"), "a.rs", &fp));
        // A missing or broken file reads as no marks.
        std::fs::write(path(dir.path()), b"{not json").unwrap();
        assert_eq!(ViewedMarks::load(dir.path()), ViewedMarks::default());
    }

    #[test]
    fn the_least_recently_used_scopes_are_dropped_past_the_cap() {
        let mut marks = ViewedMarks::default();
        for ix in 0..MAX_SCOPES + 5 {
            marks.set(&scope_key(&format!("c{ix}"), "wt"), "a.rs", "fp", true);
        }
        assert_eq!(marks.scopes.len(), MAX_SCOPES);
        assert!(!marks.is_viewed(&scope_key("c0", "wt"), "a.rs", "fp"));
        let last = MAX_SCOPES + 4;
        assert!(marks.is_viewed(&scope_key(&format!("c{last}"), "wt"), "a.rs", "fp"));
    }
}
