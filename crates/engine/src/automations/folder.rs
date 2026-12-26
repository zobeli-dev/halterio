//! The folder trigger (IM32): a run for each new file that lands in a
//! folder on this device.
//!
//! One shared `fs_watch` registration per watched folder, alive only while
//! an enabled automation has a folder trigger on it, plus a slow repair
//! scan for a watch that failed or missed something. A change rescans the
//! folder and compares it with the files already seen:
//!
//! - Only new files count. A file that changes in place is not new, and the
//!   files present the first time a folder is watched are the baseline.
//! - A new file fires once its size and modification time hold still
//!   between two scans [`SETTLE`] apart, so a download or a copy in progress
//!   doesn't start a run with half a file.
//! - Dotfiles and the temporary names browsers and copy tools write
//!   (`.crdownload`, `.part`, `~`) are skipped; their final name is the
//!   new file. An empty file, or one whose download sibling
//!   (`<name>.part`) still exists, waits until it has content and the
//!   sibling is gone: Firefox reserves the final name as an empty file first.
//! - The seen set persists, so a restart doesn't fire again for old files,
//!   and files that arrived while the engine was down still fire. The event
//!   id (`folder:<path>:<mtime>:<size>`) de-duplicates on top of that. It
//!   belongs to one running watch: when nothing watches the folder that way
//!   any more, the registry deletes it, and the next watch takes a fresh
//!   baseline ([`super::triggers::Watchers::reconcile`]).
//!
//! The run gets the file's path, never its content.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use halterio_proto::automations::FolderTrigger;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::filters;
use super::triggers::TriggerEvent;
use crate::fs_watch::FsWatchHub;

/// How long a new file's size and time must hold still.
pub(crate) const SETTLE: Duration = Duration::from_secs(2);
/// The repair scan for a watch that failed or missed something.
const REPAIR_SCAN: Duration = Duration::from_secs(2 * 60);
/// A scan stops after this many files (a recursive watch of a huge tree).
const MAX_FILES: usize = 10_000;
/// How deep a recursive scan goes.
const MAX_DEPTH: usize = 8;
/// Names that are still being written; the final name is the new file.
const TEMP_SUFFIXES: [&str; 6] = [".crdownload", ".part", ".partial", ".download", ".tmp", "~"];
/// Download names whose final name is still being written (`x.pdf.part`
/// means `x.pdf` isn't finished). Not `~` or `.tmp`: an editor's backup
/// sits next to a finished file.
const DOWNLOAD_SUFFIXES: [&str; 4] = [".crdownload", ".part", ".partial", ".download"];

/// A file's size and modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub mtime_ms: i64,
}

/// A new file that settled.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FolderHit {
    /// Absolute.
    pub path: PathBuf,
    /// The file name, what the pattern matches.
    pub name: String,
    pub size: u64,
    pub mtime_ms: i64,
}

impl FolderHit {
    pub(crate) fn event_id(&self) -> String {
        format!(
            "folder:{}:{}:{}",
            self.path.display(),
            self.mtime_ms,
            self.size
        )
    }
}

/// Absolute file path → stamp.
pub(crate) type Listing = BTreeMap<PathBuf, Stamp>;

/// A name that never fires: hidden, or still being written.
pub(crate) fn skipped_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.') || TEMP_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

/// `x.pdf` for `x.pdf.part`: the final name a download sibling stands for.
fn download_target(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let suffix = DOWNLOAD_SUFFIXES.iter().find(|s| lower.ends_with(*s))?;
    // ASCII suffix: the cut is on a char boundary.
    let base = &name[..name.len() - suffix.len()];
    (!base.is_empty() && !base.starts_with('.')).then_some(base)
}

/// The trigger's pattern matches `name` (case-insensitively; none = all).
pub(crate) fn matches(trigger: &FolderTrigger, folder: &Path, hit: &FolderHit) -> bool {
    if !trigger.recursive && hit.path.parent() != Some(folder) {
        return false;
    }
    match trigger.pattern.as_deref().map(str::trim) {
        None | Some("") => true,
        Some(pattern) => filters::glob(&pattern.to_lowercase(), &hit.name.to_lowercase()),
    }
}

/// The folder a trigger names, on this device: `~` expanded, symlinks
/// resolved. An error says why it can't be watched, in words for the editor.
pub(crate) fn resolve(path: &str) -> Result<PathBuf, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Pick a folder to watch".into());
    }
    let expanded = crate::repos::expand_home(path).map_err(|e| e.to_string())?;
    let expanded = PathBuf::from(expanded);
    if !expanded.is_absolute() {
        return Err(format!(
            "Use the folder’s full path, like ~/Downloads (not {path:?})"
        ));
    }
    match std::fs::canonicalize(&expanded) {
        Ok(folder) if folder.is_dir() => Ok(folder),
        _ => Err(format!("{path} isn’t a folder on this computer")),
    }
}

/// Whether watching `folder` with its subfolders is too broad: the
/// filesystem root or the home folder itself.
pub(crate) fn too_broad(folder: &Path) -> bool {
    folder.parent().is_none()
        || std::fs::canonicalize(crate::repos::home_dir()).is_ok_and(|home| home == folder)
}

/// One scan of a folder.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub files: Listing,
    /// Final names a download sibling is still being written for.
    pub busy: BTreeSet<PathBuf>,
    /// The scan stopped at [`MAX_FILES`]: `files` is not the whole folder.
    pub truncated: bool,
}

/// The files in `folder` (and its subfolders when `recursive`), skipping
/// hidden and temporary names. Blocking: call on the blocking pool.
pub(crate) fn scan(folder: &Path, recursive: bool) -> std::io::Result<Scan> {
    let mut out = Scan::default();
    let mut dirs = vec![(folder.to_path_buf(), 0usize)];
    let mut first = true;
    while let Some((dir, depth)) = dirs.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            // The folder itself must be readable; a subfolder may not be.
            Err(err) if first => return Err(err),
            Err(_) => continue,
        };
        first = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if skipped_name(&name) {
                if let Some(target) = download_target(&name) {
                    out.busy.insert(dir.join(target));
                }
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if recursive && depth + 1 < MAX_DEPTH {
                    dirs.push((entry.path(), depth + 1));
                }
                continue;
            }
            // Regular files only (a symlink counts by what it points at).
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            out.files.insert(
                entry.path(),
                Stamp {
                    size: meta.len(),
                    mtime_ms,
                },
            );
            if out.files.len() >= MAX_FILES {
                out.truncated = true;
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// What persists between engine runs: the files already seen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Seen {
    pub files: BTreeSet<String>,
}

/// Turns scans into new, settled files.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    /// `None` until the first scan, which is the baseline.
    seen: Option<Seen>,
    /// New files waiting to hold still, with their last stamp.
    pending: BTreeMap<PathBuf, Stamp>,
}

impl Tracker {
    pub(crate) fn new(seen: Option<Seen>) -> Self {
        Self {
            seen,
            pending: BTreeMap::new(),
        }
    }

    pub(crate) fn seen(&self) -> Option<&Seen> {
        self.seen.as_ref()
    }

    /// New files are waiting to settle: scan again after [`SETTLE`].
    pub(crate) fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    /// One scan in, the files that settled since the previous one out.
    pub(crate) fn step(&mut self, scan: &Scan) -> Vec<FolderHit> {
        let cur = &scan.files;
        let key = |p: &Path| p.to_string_lossy().to_string();
        let Some(seen) = self.seen.as_mut() else {
            // The first scan of a folder is the baseline: nothing fires.
            self.seen = Some(Seen {
                files: cur.keys().map(|p| key(p)).collect(),
            });
            self.pending.clear();
            return Vec::new();
        };
        // A file that's gone and comes back is new again. A cut-off scan
        // doesn't say what's gone: forget nothing then.
        if !scan.truncated {
            let present: BTreeSet<String> = cur.keys().map(|p| key(p)).collect();
            seen.files.retain(|f| present.contains(f));
        }
        self.pending.retain(|p, _| cur.contains_key(p));
        let mut hits = Vec::new();
        for (path, stamp) in cur {
            let k = key(path);
            if seen.files.contains(&k) {
                continue;
            }
            // Empty, or its download is still being written: not a new file
            // yet. Not pending either, so nothing polls; the write that fills
            // it (or the rename over it) brings the next scan.
            if stamp.size == 0 || scan.busy.contains(path) {
                self.pending.remove(path);
                continue;
            }
            match self.pending.get(path) {
                Some(prev) if prev == stamp => {
                    self.pending.remove(path);
                    seen.files.insert(k);
                    hits.push(FolderHit {
                        path: path.clone(),
                        name: path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        size: stamp.size,
                        mtime_ms: stamp.mtime_ms,
                    });
                }
                _ => {
                    self.pending.insert(path.clone(), *stamp);
                }
            }
        }
        hits
    }
}

/// Watch one folder until the task is aborted.
pub(crate) async fn watch(
    folder: PathBuf,
    recursive: bool,
    state: PathBuf,
    events: mpsc::UnboundedSender<TriggerEvent>,
) {
    let (changed_tx, mut changed_rx) = mpsc::unbounded_channel::<()>();
    let hub = FsWatchHub::global();
    let watch_dir = folder.clone();
    let mode = if recursive {
        notify::RecursiveMode::Recursive
    } else {
        notify::RecursiveMode::NonRecursive
    };
    let _watch = tokio::task::spawn_blocking(move || {
        hub.watch(&watch_dir, mode, move |_| {
            let _ = changed_tx.send(());
        })
    })
    .await
    .ok();
    let mut tracker = Tracker::new(super::triggers::load(&state));
    let mut warned = false;
    let mut repair = tokio::time::interval(REPAIR_SCAN);
    repair.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let waiting = tracker.waiting();
        tokio::select! {
            changed = changed_rx.recv() => {
                if changed.is_none() { return; }
                tokio::time::sleep(SETTLE).await;
                while changed_rx.try_recv().is_ok() {}
            }
            _ = repair.tick() => {}
            _ = tokio::time::sleep(SETTLE), if waiting => {}
        }
        let dir = folder.clone();
        let cur = match tokio::task::spawn_blocking(move || scan(&dir, recursive)).await {
            Ok(Ok(cur)) => cur,
            Ok(Err(err)) => {
                if !std::mem::replace(&mut warned, true) {
                    tracing::warn!(folder = %folder.display(), error = %err, "automations: reading the watched folder failed");
                }
                continue;
            }
            Err(_) => continue,
        };
        if cur.truncated && !std::mem::replace(&mut warned, true) {
            tracing::warn!(folder = %folder.display(), max = MAX_FILES, "automations: the watched folder is too large to watch completely");
        }
        let before = tracker.seen().cloned();
        let hits = tracker.step(&cur);
        if tracker.seen() != before.as_ref()
            && let Some(seen) = tracker.seen()
        {
            super::triggers::save(&state, seen);
        }
        if !hits.is_empty()
            && events
                .send(TriggerEvent::Folder {
                    folder: folder.clone(),
                    hits,
                })
                .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    fn names(hits: &[FolderHit]) -> Vec<&str> {
        hits.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn a_new_file_fires_once_after_it_settles() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        write(&folder.join("old.pdf"), "already here");
        let mut tracker = Tracker::new(None);
        // The first scan is the baseline.
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        assert!(!tracker.waiting());

        write(&folder.join("invoice.pdf"), "new");
        assert!(
            tracker.step(&scan(folder, false).unwrap()).is_empty(),
            "a new file waits one scan to settle"
        );
        assert!(tracker.waiting());
        let hits = tracker.step(&scan(folder, false).unwrap());
        assert_eq!(names(&hits), vec!["invoice.pdf"]);
        assert_eq!(hits[0].path, folder.join("invoice.pdf"));
        assert_eq!(hits[0].size, 3);
        assert!(
            hits[0]
                .event_id()
                .starts_with(&format!("folder:{}:", folder.join("invoice.pdf").display()))
        );
        // Again: nothing.
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        assert!(!tracker.waiting());
    }

    #[test]
    fn a_file_still_growing_waits() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let mut tracker = Tracker::new(None);
        tracker.step(&scan(folder, false).unwrap());
        write(&folder.join("movie.mov"), "a");
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        write(&folder.join("movie.mov"), "ab");
        assert!(
            tracker.step(&scan(folder, false).unwrap()).is_empty(),
            "it grew"
        );
        assert_eq!(
            names(&tracker.step(&scan(folder, false).unwrap())),
            vec!["movie.mov"]
        );
    }

    #[test]
    fn a_rewrite_is_not_new_but_a_file_that_comes_back_is() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        write(&folder.join("notes.txt"), "v1");
        let mut tracker = Tracker::new(None);
        tracker.step(&scan(folder, false).unwrap());
        write(&folder.join("notes.txt"), "version two");
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        assert!(!tracker.waiting(), "a changed file is not new");

        std::fs::remove_file(folder.join("notes.txt")).unwrap();
        tracker.step(&scan(folder, false).unwrap());
        write(&folder.join("notes.txt"), "again");
        tracker.step(&scan(folder, false).unwrap());
        assert_eq!(
            names(&tracker.step(&scan(folder, false).unwrap())),
            vec!["notes.txt"]
        );
    }

    #[test]
    fn a_restart_does_not_fire_again_but_catches_what_arrived_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        write(&folder.join("a.txt"), "a");
        let mut tracker = Tracker::new(None);
        tracker.step(&scan(folder, false).unwrap());
        write(&folder.join("b.txt"), "b");
        tracker.step(&scan(folder, false).unwrap());
        assert_eq!(
            names(&tracker.step(&scan(folder, false).unwrap())),
            vec!["b.txt"]
        );
        // Persist, as the watcher does, and come back.
        let state = dir.path().join("state").join("folder.json");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        super::super::triggers::save(&state, tracker.seen().unwrap());
        write(&folder.join("c.txt"), "c");
        let mut restarted = Tracker::new(super::super::triggers::load(&state));
        assert!(restarted.step(&scan(folder, false).unwrap()).is_empty());
        assert_eq!(
            names(&restarted.step(&scan(folder, false).unwrap())),
            vec!["c.txt"],
            "only the file that arrived while the engine was down"
        );
    }

    #[test]
    fn hidden_and_partial_files_and_subfolders_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let mut tracker = Tracker::new(None);
        tracker.step(&scan(folder, false).unwrap());
        for name in [
            ".DS_Store",
            "report.pdf.crdownload",
            "big.iso.part",
            "draft.txt~",
            "Song.MP3.PART",
        ] {
            write(&folder.join(name), "x");
        }
        std::fs::create_dir(folder.join("sub")).unwrap();
        write(&folder.join("sub").join("deep.txt"), "x");
        tracker.step(&scan(folder, false).unwrap());
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        assert!(!tracker.waiting());

        // With subfolders, the deep file counts.
        let mut deep = Tracker::new(Some(Seen::default()));
        deep.step(&scan(folder, true).unwrap());
        let hits = deep.step(&scan(folder, true).unwrap());
        assert_eq!(names(&hits), vec!["deep.txt"]);
    }

    /// The real watch: a file dropped in fires once, through `fs_watch`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_watch_reports_a_dropped_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(dir.path()).unwrap().join("in");
        std::fs::create_dir(&folder).unwrap();
        write(&folder.join("before.txt"), "baseline");
        let state = dir.path().join("state.json");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(watch(folder.clone(), false, state.clone(), tx));
        // Wait for the first scan's baseline (saved right after it).
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !state.exists() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(state.exists(), "the baseline within 20 s");
        write(&folder.join("dropped.txt"), "hello");
        let event = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .expect("an event within 20 s")
            .expect("the channel is open");
        let TriggerEvent::Folder { folder: got, hits } = event else {
            panic!("a folder event");
        };
        assert_eq!(got, folder);
        assert_eq!(names(&hits), vec!["dropped.txt"]);
        assert!(
            tokio::time::timeout(Duration::from_secs(6), rx.recv())
                .await
                .is_err(),
            "once"
        );
        task.abort();
        let seen: Seen = super::super::triggers::load(&state).unwrap();
        assert_eq!(seen.files.len(), 2);
    }

    /// Firefox reserves the final name as an empty file and writes to
    /// `<name>.part`: the run waits for the finished file.
    #[test]
    fn an_empty_placeholder_waits_for_its_download() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let mut tracker = Tracker::new(None);
        tracker.step(&scan(folder, false).unwrap());
        write(&folder.join("report.pdf"), "");
        write(&folder.join("report.pdf.part"), "half");
        for _ in 0..3 {
            assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
            assert!(!tracker.waiting(), "nothing polls for it");
        }
        // Content, but the download is still going.
        write(&folder.join("report.pdf"), "early bytes");
        for _ in 0..2 {
            assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        }
        // Done: the .part is moved over the placeholder.
        std::fs::rename(folder.join("report.pdf.part"), folder.join("report.pdf")).unwrap();
        assert!(tracker.step(&scan(folder, false).unwrap()).is_empty());
        let hits = tracker.step(&scan(folder, false).unwrap());
        assert_eq!(names(&hits), vec!["report.pdf"]);
        assert_eq!(hits[0].size, 4);
        // An editor's backup next to a finished file doesn't hold it back.
        write(&folder.join("notes.txt~"), "old");
        write(&folder.join("notes.txt"), "new");
        tracker.step(&scan(folder, false).unwrap());
        assert_eq!(
            names(&tracker.step(&scan(folder, false).unwrap())),
            vec!["notes.txt"]
        );
    }

    /// A scan cut off at the file limit doesn't forget the files it missed.
    #[test]
    fn a_cut_off_scan_forgets_nothing() {
        let stamp = Stamp {
            size: 1,
            mtime_ms: 1,
        };
        let full = Scan {
            files: [
                (PathBuf::from("/w/a"), stamp),
                (PathBuf::from("/w/b"), stamp),
            ]
            .into(),
            ..Scan::default()
        };
        let cut = Scan {
            files: [(PathBuf::from("/w/a"), stamp)].into(),
            truncated: true,
            ..Scan::default()
        };
        let mut tracker = Tracker::new(None);
        tracker.step(&full);
        assert!(tracker.step(&cut).is_empty());
        assert!(tracker.step(&full).is_empty());
        assert!(tracker.step(&full).is_empty(), "b was never forgotten");
        assert_eq!(tracker.seen().unwrap().files.len(), 2);
    }

    #[test]
    fn patterns_match_the_name_without_case() {
        let folder = Path::new("/watch");
        let hit = |path: &str| FolderHit {
            path: PathBuf::from(path),
            name: Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string(),
            size: 1,
            mtime_ms: 1,
        };
        let trigger = |pattern: Option<&str>, recursive: bool| FolderTrigger {
            path: "/watch".into(),
            pattern: pattern.map(str::to_string),
            recursive,
        };
        assert!(matches(
            &trigger(Some("*.pdf"), false),
            folder,
            &hit("/watch/Invoice.PDF")
        ));
        assert!(!matches(
            &trigger(Some("*.pdf"), false),
            folder,
            &hit("/watch/a.png")
        ));
        assert!(matches(&trigger(None, false), folder, &hit("/watch/a.png")));
        assert!(matches(
            &trigger(Some(" "), false),
            folder,
            &hit("/watch/a.png")
        ));
        assert!(
            !matches(&trigger(None, false), folder, &hit("/watch/sub/a.png")),
            "a subfolder's file needs a recursive trigger"
        );
        assert!(matches(
            &trigger(None, true),
            folder,
            &hit("/watch/sub/a.png")
        ));
    }

    #[test]
    fn resolve_wants_an_existing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let resolved = resolve(&dir.path().to_string_lossy()).unwrap();
        assert_eq!(resolved, std::fs::canonicalize(dir.path()).unwrap());
        assert!(resolve("").is_err());
        assert!(resolve("Downloads").unwrap_err().contains("full path"));
        let file = dir.path().join("f.txt");
        write(&file, "x");
        assert!(
            resolve(&file.to_string_lossy())
                .unwrap_err()
                .contains("isn’t a folder")
        );
        assert!(resolve(&dir.path().join("gone").to_string_lossy()).is_err());
        assert!(too_broad(Path::new("/")));
        assert!(!too_broad(&resolved));
    }
}
