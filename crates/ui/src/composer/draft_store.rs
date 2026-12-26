//! Saved drafts on this device (`docs/design/inbox.md`, T8). One folder per draft
//! under `composer-drafts/` beside `ui-settings.json`: `draft.json` holds all but the
//! bytes, and each attachment's bytes sit in a file named by its position. A folder
//! appears whole (written aside, then renamed), so a crash can't leave half a draft.
//!
//! Disk work runs on the background executor, one step at a time in the order it was
//! asked for, so deleting a draft can't overtake its write. Only the summaries stay
//! in memory: attachments can be large, and most drafts are never opened again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use futures::channel::oneshot;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::attachments::StagedAttachment;

const DIR_NAME: &str = "composer-drafts";
const MANIFEST: &str = "draft.json";
/// Deleted drafts wait here for the toast's Undo; emptied at the next start.
const TRASH: &str = ".trash";
/// A folder still being written; left behind only by a crash.
const PARTIAL: &str = ".partial";

/// What a draft puts back in the composer.
#[derive(Clone)]
pub(crate) struct DraftContents {
    pub text: String,
    pub attachments: Vec<StagedAttachment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedFile {
    name: String,
    mention: Option<u32>,
    bytes: u64,
}

impl SavedFile {
    fn new(attachment: &StagedAttachment) -> Self {
        Self {
            name: attachment.name.clone(),
            mention: attachment.mention,
            bytes: attachment.bytes().len() as u64,
        }
    }
}

/// A screenshot from the removed Appshots feature in a draft saved before
/// its removal. It comes back as an ordinary image attachment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyAppshot {
    screenshot: SavedFile,
}

/// One draft as the list knows it; `draft.json` on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DraftSummary {
    /// The folder's name, never read from the file.
    #[serde(skip)]
    pub id: String,
    pub text: String,
    pub saved_at: DateTime<Utc>,
    /// Where it was written, to tell drafts apart in the list.
    pub project: Option<String>,
    pub chat: Option<String>,
    attachments: Vec<SavedFile>,
    /// Always written (empty), since older builds require the field.
    #[serde(default, rename = "appshots")]
    legacy_appshots: Vec<LegacyAppshot>,
    /// The text of the paste cards in `text`, by card id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pastes: std::collections::BTreeMap<String, String>,
}

impl DraftSummary {
    pub(crate) fn new(
        contents: &DraftContents,
        project: Option<String>,
        chat: Option<String>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            text: contents.text.clone(),
            saved_at: Utc::now(),
            project,
            chat,
            attachments: contents.attachments.iter().map(SavedFile::new).collect(),
            pastes: super::paste_card::payloads(&contents.text),
            legacy_appshots: Vec::new(),
        }
    }

    /// Attachments, legacy Appshot screenshots included, for the list.
    pub(crate) fn attachment_count(&self) -> usize {
        self.attachments.len() + self.legacy_appshots.len()
    }
}

fn attachment_file(index: usize) -> String {
    format!("attachment-{index}")
}

fn legacy_appshot_file(index: usize) -> String {
    format!("appshot-{index}")
}

fn write_draft(root: &Path, summary: &DraftSummary, contents: &DraftContents) -> io::Result<()> {
    let partial = root.join(format!("{}{PARTIAL}", summary.id));
    fs::create_dir_all(&partial)?;
    let written = (|| {
        for (index, attachment) in contents.attachments.iter().enumerate() {
            fs::write(partial.join(attachment_file(index)), attachment.bytes())?;
        }
        fs::write(partial.join(MANIFEST), serde_json::to_vec(summary)?)?;
        fs::rename(&partial, root.join(&summary.id))
    })();
    if written.is_err() {
        fs::remove_dir_all(&partial).ok();
    }
    written
}

fn read_draft(root: &Path, summary: &DraftSummary) -> io::Result<DraftContents> {
    let folder = root.join(&summary.id);
    let restored = |file: &SavedFile, on_disk: String| {
        fs::read(folder.join(on_disk))
            .map(|bytes| StagedAttachment::restored(file.name.clone(), file.mention, bytes))
    };
    let legacy = summary
        .legacy_appshots
        .iter()
        .enumerate()
        .map(|(index, shot)| restored(&shot.screenshot, legacy_appshot_file(index)));
    let attachments = summary
        .attachments
        .iter()
        .enumerate()
        .map(|(index, file)| restored(file, attachment_file(index)))
        .chain(legacy)
        .collect::<io::Result<_>>()?;
    Ok(DraftContents {
        text: summary.text.clone(),
        attachments,
    })
}

/// Every draft on disk, newest first. Clears what an earlier run left behind.
fn list_drafts(root: &Path) -> Vec<DraftSummary> {
    fs::remove_dir_all(root.join(TRASH)).ok();
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(PARTIAL) {
            fs::remove_dir_all(entry.path()).ok();
            continue;
        }
        let manifest = fs::read(entry.path().join(MANIFEST));
        match manifest.map(|bytes| serde_json::from_slice::<DraftSummary>(&bytes)) {
            Ok(Ok(mut summary)) => {
                summary.id = name;
                super::paste_card::restore_payloads(&summary.pastes);
                drafts.push(summary);
            }
            // Left on disk: a newer build's file isn't ours to delete.
            Ok(Err(error)) => tracing::warn!(%error, %name, "unreadable saved draft"),
            Err(error) => tracing::warn!(%error, %name, "unreadable saved draft"),
        }
    }
    drafts.sort_by_key(|draft| std::cmp::Reverse(draft.saved_at));
    drafts
}

fn trash_draft(root: &Path, id: &str) -> io::Result<()> {
    fs::create_dir_all(root.join(TRASH))?;
    fs::rename(root.join(id), root.join(TRASH).join(id))
}

fn restore_draft(root: &Path, id: &str) -> io::Result<()> {
    fs::rename(root.join(TRASH).join(id), root.join(id))
}

/// A draft in the list. `unsaved` keeps the contents until they're on disk, which
/// also covers a write that failed: the draft stays usable until the app quits.
#[derive(Clone)]
pub(crate) struct SavedDraft {
    pub summary: DraftSummary,
    unsaved: Option<DraftContents>,
}

pub(crate) struct DraftStore {
    root: PathBuf,
    /// Newest first.
    drafts: Vec<SavedDraft>,
    /// The newest disk step; the next one waits for it.
    last_step: Option<Task<()>>,
}

impl DraftStore {
    fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut store = Self {
            root,
            drafts: Vec::new(),
            last_step: None,
        };
        let listed = store.step(list_drafts, cx);
        cx.spawn(async move |this, cx| {
            let listed = listed.await.unwrap_or_default();
            this.update(cx, |store, cx| {
                for summary in listed {
                    store.insert(SavedDraft {
                        summary,
                        unsaved: None,
                    });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        store
    }

    /// Run `work` after every step asked for before it.
    fn step<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Path) -> T + Send + 'static,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<T> {
        let (done, result) = oneshot::channel();
        let root = self.root.clone();
        let previous = self.last_step.take();
        self.last_step = Some(cx.background_executor().spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            done.send(work(&root)).ok();
        }));
        result
    }

    fn insert(&mut self, draft: SavedDraft) {
        if self.get(&draft.summary.id).is_some() {
            return;
        }
        let at = self
            .drafts
            .partition_point(|other| other.summary.saved_at > draft.summary.saved_at);
        self.drafts.insert(at, draft);
    }

    fn remove(&mut self, id: &str) -> Option<SavedDraft> {
        let at = self.drafts.iter().position(|d| d.summary.id == id)?;
        Some(self.drafts.remove(at))
    }

    /// Newest first.
    pub(crate) fn list(&self) -> impl Iterator<Item = &DraftSummary> {
        self.drafts.iter().map(|draft| &draft.summary)
    }

    pub(crate) fn get(&self, id: &str) -> Option<&DraftSummary> {
        self.list().find(|summary| summary.id == id)
    }

    /// The files of a draft's first images, legacy Appshots after attachments: only the
    /// summaries stay in memory, so the tray draws its thumbnails from these.
    pub(crate) fn image_files(&self, draft: &DraftSummary, limit: usize) -> Vec<PathBuf> {
        let folder = self.root.join(&draft.id);
        let attachments = draft
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, file)| crate::attachments::is_image_path(&file.name))
            .map(|(index, _)| attachment_file(index));
        let legacy = (0..draft.legacy_appshots.len()).map(legacy_appshot_file);
        attachments
            .chain(legacy)
            .take(limit)
            .map(|file| folder.join(file))
            .collect()
    }

    pub(crate) fn save(
        &mut self,
        summary: DraftSummary,
        contents: DraftContents,
        cx: &mut Context<Self>,
    ) {
        let id = summary.id.clone();
        let written = self.step(
            {
                let (summary, contents) = (summary.clone(), contents.clone());
                move |root: &Path| write_draft(root, &summary, &contents)
            },
            cx,
        );
        self.insert(SavedDraft {
            summary,
            unsaved: Some(contents),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let written = written.await;
            this.update(cx, |store, cx| match written {
                Ok(Ok(())) => {
                    if let Some(draft) = store.drafts.iter_mut().find(|d| d.summary.id == id) {
                        draft.unsaved = None;
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "couldn't write a saved draft");
                    crate::toast::error(
                        cx,
                        "Couldn’t write the draft to disk. It’ll be gone when Halterio quits.",
                    );
                }
                // The store is going away with the app.
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// Take a draft off the list and read it. It stays on disk until
    /// [`Self::forget`]; a failed read puts it back on the list.
    pub(crate) fn take(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<(SavedDraft, DraftContents), String>> {
        let Some(draft) = self.remove(id) else {
            return Task::ready(Err("That draft is gone.".into()));
        };
        cx.notify();
        if let Some(contents) = draft.unsaved.clone() {
            return Task::ready(Ok((draft, contents)));
        }
        let summary = draft.summary.clone();
        let read = self.step(move |root: &Path| read_draft(root, &summary), cx);
        cx.spawn(async move |this, cx| {
            let failure = match read.await {
                Ok(Ok(contents)) => return Ok((draft, contents)),
                Ok(Err(error)) => crate::user_error::describe("read that draft", error),
                Err(error) => crate::user_error::describe("read that draft", error),
            };
            this.update(cx, |store, cx| {
                store.insert(draft);
                cx.notify();
            })
            .ok();
            Err(failure)
        })
    }

    /// A taken draft that can't be used right now goes back on the list.
    pub(crate) fn put_back(&mut self, draft: SavedDraft, cx: &mut Context<Self>) {
        self.insert(draft);
        cx.notify();
    }

    /// A taken draft is in the composer now: remove it from disk.
    pub(crate) fn forget(&mut self, id: String, cx: &mut Context<Self>) {
        drop(self.step(
            move |root: &Path| fs::remove_dir_all(root.join(id)).ok(),
            cx,
        ));
    }

    /// Take a draft off the list for good, unless [`Self::undelete`] follows.
    pub(crate) fn delete(&mut self, id: &str, cx: &mut Context<Self>) -> Option<SavedDraft> {
        let draft = self.remove(id)?;
        let id = id.to_string();
        drop(self.step(move |root: &Path| trash_draft(root, &id).ok(), cx));
        cx.notify();
        Some(draft)
    }

    pub(crate) fn undelete(&mut self, draft: SavedDraft, cx: &mut Context<Self>) {
        let id = draft.summary.id.clone();
        drop(self.step(move |root: &Path| restore_draft(root, &id).ok(), cx));
        self.insert(draft);
        cx.notify();
    }
}

struct GlobalDraftStore(Entity<DraftStore>);

impl Global for GlobalDraftStore {}

/// Open the store for this app, once.
pub(crate) fn init(data_dir: &Path, cx: &mut App) -> Entity<DraftStore> {
    if let Some(store) = store(cx) {
        return store;
    }
    let root = data_dir.join(DIR_NAME);
    let store = cx.new(|cx| DraftStore::new(root, cx));
    cx.set_global(GlobalDraftStore(store.clone()));
    store
}

pub(crate) fn store(cx: &App) -> Option<Entity<DraftStore>> {
    cx.try_global::<GlobalDraftStore>()
        .map(|store| store.0.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attachments;

    fn contents() -> DraftContents {
        let mut image = attachments::stage_png_bytes("Image 2".into(), vec![1, 2, 3]);
        image.mention = Some(2);
        DraftContents {
            text: "look at [Image 2](halterio-image:2)".into(),
            attachments: vec![
                image,
                StagedAttachment::restored("notes.md".into(), None, b"# hi".to_vec()),
            ],
        }
    }

    #[test]
    fn a_draft_survives_the_disk_with_its_attachments() {
        let dir = tempfile::tempdir().unwrap();
        let contents = contents();
        let summary = DraftSummary::new(&contents, Some("halterio".into()), None);
        write_draft(dir.path(), &summary, &contents).unwrap();

        let listed = list_drafts(dir.path());
        assert_eq!(listed, std::slice::from_ref(&summary));
        assert_eq!(listed[0].attachment_count(), 2);

        let read = read_draft(dir.path(), &listed[0]).unwrap();
        assert_eq!(read.text, contents.text);
        assert_eq!(read.attachments[0].name, "Image 2.png");
        assert_eq!(read.attachments[0].mention, Some(2));
        assert!(read.attachments[0].image().is_some());
        assert_eq!(read.attachments[0].bytes(), [1, 2, 3]);
        assert_eq!(read.attachments[1].name, "notes.md");
        assert!(read.attachments[1].image().is_none());
        assert_eq!(read.attachments[1].bytes(), b"# hi");
        assert_eq!(read.attachments.len(), 2);
    }

    /// A draft saved with an Appshot before the feature's removal opens with
    /// the screenshot as an ordinary image attachment.
    #[test]
    fn a_legacy_appshot_comes_back_as_an_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("old");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("appshot-0"), [9; 8]).unwrap();
        fs::write(
            folder.join(MANIFEST),
            serde_json::json!({
                "text": "look",
                "savedAt": Utc::now(),
                "project": null,
                "chat": null,
                "attachments": [],
                "appshots": [{
                    "id": "shot",
                    "appName": "Safari",
                    "bundleIdentifier": "com.apple.Safari",
                    "windowTitle": "Docs",
                    "accessibilityVersion": 1,
                    "accessibility": "<page/>",
                    "accessibilityTruncated": false,
                    "screenshot": {"name": "Safari.png", "mention": null, "bytes": 8},
                    "screenshotDimensions": [4, 2],
                    "capturedAt": Utc::now(),
                }],
            })
            .to_string(),
        )
        .unwrap();
        let listed = list_drafts(dir.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].attachment_count(), 1);
        let read = read_draft(dir.path(), &listed[0]).unwrap();
        assert_eq!(read.attachments.len(), 1);
        assert_eq!(read.attachments[0].name, "Safari.png");
        assert_eq!(read.attachments[0].bytes(), [9; 8]);
        // New drafts still write the field older builds require.
        let summary = DraftSummary::new(&read, None, None);
        let json = serde_json::to_value(&summary).unwrap();
        assert_eq!(json["appshots"], serde_json::json!([]));
    }

    #[test]
    fn listing_clears_leftovers_and_skips_what_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(format!("half{PARTIAL}"))).unwrap();
        fs::create_dir_all(dir.path().join(TRASH).join("deleted")).unwrap();
        fs::create_dir_all(dir.path().join("broken")).unwrap();
        fs::write(dir.path().join("broken").join(MANIFEST), "{").unwrap();

        assert!(list_drafts(dir.path()).is_empty());
        assert!(!dir.path().join(format!("half{PARTIAL}")).exists());
        assert!(!dir.path().join(TRASH).exists());
        assert!(dir.path().join("broken").exists(), "kept for a newer build");
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let contents = contents();
        let summary = DraftSummary::new(&contents, None, None);
        // A file where the finished folder goes makes the last step fail.
        fs::write(dir.path().join(&summary.id), "in the way").unwrap();
        assert!(write_draft(dir.path(), &summary, &contents).is_err());
        assert!(!dir.path().join(format!("{}{PARTIAL}", summary.id)).exists());
    }

    #[gpui::test]
    fn a_delete_never_overtakes_the_write(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = cx.update(|cx| init(dir.path(), cx));
        let contents = contents();
        let summary = DraftSummary::new(&contents, None, None);
        let id = summary.id.clone();
        let deleted = store.update(cx, |store, cx| {
            store.save(summary, contents, cx);
            store.delete(&id, cx).unwrap()
        });
        cx.run_until_parked();
        let root = dir.path().join(DIR_NAME);
        assert!(!root.join(&id).exists());
        assert!(root.join(TRASH).join(&id).exists());

        store.update(cx, |store, cx| store.undelete(deleted, cx));
        cx.run_until_parked();
        assert!(root.join(&id).exists());
        assert_eq!(store.read_with(cx, |store, _| store.list().count()), 1);
    }

    #[gpui::test]
    fn the_list_comes_back_after_a_restart(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(DIR_NAME);
        fs::create_dir_all(&root).unwrap();
        let contents = contents();
        let older = DraftSummary {
            saved_at: Utc::now() - chrono::Duration::hours(1),
            ..DraftSummary::new(&contents, None, None)
        };
        let newer = DraftSummary::new(&contents, None, None);
        write_draft(&root, &older, &contents).unwrap();
        write_draft(&root, &newer, &contents).unwrap();

        let store = cx.update(|cx| init(dir.path(), cx));
        cx.run_until_parked();
        let ids: Vec<_> =
            store.read_with(cx, |store, _| store.list().map(|d| d.id.clone()).collect());
        assert_eq!(ids, [newer.id, older.id]);
    }

    #[gpui::test]
    fn a_failed_read_keeps_the_draft_on_the_list(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = cx.update(|cx| init(dir.path(), cx));
        let contents = contents();
        let summary = DraftSummary::new(&contents, None, None);
        let id = summary.id.clone();
        store.update(cx, |store, cx| store.save(summary, contents, cx));
        cx.run_until_parked();
        fs::remove_file(dir.path().join(DIR_NAME).join(&id).join(attachment_file(0))).unwrap();

        let taken = store.update(cx, |store, cx| store.take(&id, cx));
        cx.run_until_parked();
        assert!(futures::executor::block_on(taken).is_err());
        assert_eq!(store.read_with(cx, |store, _| store.list().count()), 1);
    }
}
