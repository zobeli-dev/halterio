//! The prompt library (IM21, `docs/IMPLEMENTATION_PLAN.md` Phase 15): every
//! prompt sent by hand from this device's composer, in any session, to find
//! again, star, and put back into a draft. Prompt recall
//! (`composer::prompt_history`) steps through one session's messages with
//! ↑ and ↓; this searches all of them.
//!
//! - [`store`]: what goes in, the file, the cap, search. No GPUI.
//! - [`PromptLibraryStore`]: the device-wide copy in memory, read the first
//!   time the library opens (nothing is read at startup), and the disk
//!   steps, run one at a time off the main thread.
//! - [`panel`]: the list with search and preview that floats above a
//!   composer (Mod+Shift+H, or "Open prompt library" in the command palette).
//! - [`settings_card`]: Settings → General → Prompt library.
//!
//! The library stays on the device it was typed on; it isn't synced.

use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};

pub mod panel;
mod settings_card;
pub mod store;

pub use panel::{PromptLibraryEvent, PromptLibraryPanel};
pub use settings_card::PromptLibraryCard;
use store::{CAP, Library, Prompt, Step};

gpui::actions!(
    prompt_library,
    [
        /// Open the prompt library over the focused composer.
        OpenPromptLibrary
    ]
);

/// A first send in a run checks whether the file has grown enough to be
/// worth compacting, without keeping what it read.
const COMPACT_CHECK_BYTES: u64 = 1 << 20;

/// How the library's read is going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadState {
    /// Not asked for yet.
    NotLoaded,
    Loading,
    Loaded,
    /// The file couldn't be read; the list is empty and says so.
    Failed(String),
}

pub struct PromptLibraryStore {
    file: PathBuf,
    library: Library,
    load: LoadState,
    /// Steps taken while the read was under way, applied when it lands.
    pending: Vec<Step>,
    /// The newest disk step; the next one waits for it.
    last_step: Option<Task<()>>,
    /// Whether this run's first send has looked at the file's size.
    size_checked: bool,
    /// Bumped on every change, so a list knows to search again.
    revision: u64,
}

impl PromptLibraryStore {
    fn new(file: PathBuf) -> Self {
        Self {
            file,
            library: Library::default(),
            load: LoadState::NotLoaded,
            pending: Vec::new(),
            last_step: None,
            size_checked: false,
            revision: 0,
        }
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    pub fn load_state(&self) -> &LoadState {
        &self.load
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Run `work` after every step asked for before it.
    fn step<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Path) -> T + Send + 'static,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<T> {
        let (done, result) = oneshot::channel();
        let file = self.file.clone();
        let previous = self.last_step.take();
        self.last_step = Some(cx.background_executor().spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            done.send(work(&file)).ok();
        }));
        result
    }

    /// Read the file, the first time only.
    pub fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.load, LoadState::NotLoaded) {
            return;
        }
        self.load = LoadState::Loading;
        cx.notify();
        let read = self.step(|file| store::load(file, CAP), cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |store, cx| {
                match read {
                    Ok(Ok(library)) => {
                        store.library = library;
                        for step in std::mem::take(&mut store.pending) {
                            store.library.apply(step);
                        }
                        store.library.enforce_cap(CAP);
                        store.load = LoadState::Loaded;
                    }
                    Ok(Err(error)) => {
                        store.load = LoadState::Failed(crate::user_error::describe(
                            "read the prompt library",
                            error,
                        ));
                    }
                    // The app is going away.
                    Err(_) => return,
                }
                store.revision += 1;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Take `step` in memory (or hold it for a read under way) and on disk.
    fn take(&mut self, step: Step, cx: &mut Context<Self>) {
        match self.load {
            LoadState::Loaded => {
                self.library.apply(step.clone());
                self.library.enforce_cap(CAP);
            }
            LoadState::Loading => self.pending.push(step.clone()),
            LoadState::NotLoaded | LoadState::Failed(_) => {}
        }
        self.revision += 1;
        cx.notify();
        let check_size = !std::mem::replace(&mut self.size_checked, true)
            && matches!(self.load, LoadState::NotLoaded);
        drop(self.step(
            move |file| {
                if let Err(error) = store::append(file, &step) {
                    tracing::warn!(%error, "couldn’t write to the prompt library");
                    return;
                }
                if check_size
                    && std::fs::metadata(file).is_ok_and(|m| m.len() > COMPACT_CHECK_BYTES)
                {
                    // Compacts when it's worth it; the copy is dropped.
                    let _ = store::load(file, CAP);
                }
            },
            cx,
        ));
    }

    /// A prompt was sent from a composer here.
    pub fn record(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.take(Step::Add(prompt), cx);
    }

    pub fn set_starred(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.take(
            Step::Star {
                id: id.to_owned(),
                on,
            },
            cx,
        );
    }

    /// Take a prompt out of the library. Returns it, for an Undo.
    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Prompt> {
        let removed = self.library.get(id).cloned();
        self.take(Step::Remove { id: id.to_owned() }, cx);
        removed
    }

    /// Put back a prompt [`Self::remove`] took, star and all.
    pub fn restore(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.take(Step::Add(prompt), cx);
    }

    /// "Clear prompt history": every prompt but the starred ones.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.take(Step::Clear, cx);
    }

    /// Wait for every disk step asked for so far (tests and fixtures).
    pub fn flushed(&mut self, cx: &mut Context<Self>) -> oneshot::Receiver<()> {
        self.step(|_| (), cx)
    }
}

struct GlobalPromptLibrary(Entity<PromptLibraryStore>);

impl Global for GlobalPromptLibrary {}

/// Set up the store for this app, once. Reads nothing.
pub fn init(data_dir: &Path, cx: &mut App) -> Entity<PromptLibraryStore> {
    if let Some(store) = library(cx) {
        return store;
    }
    let store = cx.new(|_| PromptLibraryStore::new(store::path(data_dir)));
    cx.set_global(GlobalPromptLibrary(store.clone()));
    store
}

pub fn library(cx: &App) -> Option<Entity<PromptLibraryStore>> {
    cx.try_global::<GlobalPromptLibrary>()
        .map(|store| store.0.clone())
}

/// Whether the library is on and set up, so it can be opened.
pub fn available(cx: &App) -> bool {
    crate::settings::prompt_library_enabled(cx) && library(cx).is_some()
}

/// What the composer knows about a prompt it just sent.
#[derive(Debug, Clone, Default)]
pub struct SentPrompt {
    /// The draft as typed, its paste and selection cards as cards.
    pub text: String,
    /// The same with each card's text in its place: what was sent, and
    /// what the size limit and the prompt's identity go by.
    pub expanded: String,
    /// The cards' texts, by card id.
    pub pastes: std::collections::BTreeMap<String, String>,
    pub attachments: u32,
    pub chat_id: Option<String>,
    pub session_title: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    /// The uploads that went with it ([`store::SavedFile`]).
    pub files: Vec<store::SavedFile>,
    /// The devices holding them, in the order to ask.
    pub hosts: Vec<String>,
    /// The message id the send minted.
    pub message_id: Option<String>,
}

/// A prompt as the conversation shows it: images, files, commands and
/// skills as their chip labels, never their link markup. What the list
/// shows and what search matches.
pub fn visible_text(raw: &str) -> std::borrow::Cow<'_, str> {
    match crate::composer::library_chips(raw) {
        Some((display, _)) => std::borrow::Cow::Owned(display.replace('\u{a0}', " ")),
        None => std::borrow::Cow::Borrowed(raw),
    }
}

/// [`visible_text`] with the chips' ranges in it, for drawing them as chips.
pub fn chip_text(raw: &str) -> (String, Vec<std::ops::Range<usize>>) {
    match crate::composer::library_chips(raw) {
        Some((display, spans)) => (display, spans.into_iter().map(|span| span.range).collect()),
        None => (raw.to_owned(), Vec::new()),
    }
}

/// Record a prompt sent by hand from a composer on this device, if the
/// library is on and the prompt belongs in it ([`store::admit`]).
pub fn record_sent(sent: SentPrompt, cx: &mut App) {
    if !crate::settings::prompt_library_enabled(cx) {
        return;
    }
    let Some(store) = library(cx) else {
        return;
    };
    // A card counts as its text.
    let expanded = if sent.expanded.is_empty() {
        sent.text.as_str()
    } else {
        sent.expanded.as_str()
    };
    let Some(expanded) = store::admit(store::Sender::Composer, expanded) else {
        return;
    };
    let mut prompt = Prompt::sent(sent.text.trim(), chrono::Utc::now().timestamp_millis());
    // Pasting the same text again makes a new card id: the same prompt.
    prompt.id = store::prompt_id(expanded);
    prompt.pastes = sent.pastes;
    prompt.chat_id = sent.chat_id;
    prompt.session_title = sent.session_title;
    prompt.project_id = sent.project_id;
    prompt.project_name = sent.project_name;
    prompt.attachments = sent.attachments;
    prompt.files = sent.files;
    prompt.hosts = sent.hosts;
    prompt.message_id = sent.message_id;
    store.update(cx, |store, cx| store.record(prompt, cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn sent(text: &str, chat: &str) -> SentPrompt {
        SentPrompt {
            text: text.into(),
            chat_id: Some(chat.into()),
            ..Default::default()
        }
    }

    #[gpui::test]
    fn sends_land_on_disk_without_a_read_and_show_once_opened(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(
                crate::settings::UiSettings::default(),
                dir.path().to_path_buf(),
                cx,
            )
        });
        let store = cx.update(|cx| init(dir.path(), cx));
        cx.update(|cx| {
            record_sent(sent("first", "a"), cx);
            record_sent(sent(&"x".repeat(store::MAX_CHARS + 1), "a"), cx);
            record_sent(sent("second", "a"), cx);
        });
        let _flushed = store.update(cx, |store, cx| store.flushed(cx));
        cx.run_until_parked();
        assert_eq!(
            store.read_with(cx, |store, _| store.load_state().clone()),
            LoadState::NotLoaded,
            "sending reads nothing"
        );
        let text = std::fs::read_to_string(store::path(dir.path())).unwrap();
        assert_eq!(text.lines().count(), 2, "the oversized prompt stayed out");

        store.update(cx, |store, cx| store.ensure_loaded(cx));
        cx.run_until_parked();
        let texts: Vec<String> = store.read_with(cx, |store, _| {
            store
                .library()
                .prompts()
                .iter()
                .map(|p| p.text.clone())
                .collect()
        });
        assert_eq!(texts, ["second", "first"]);
    }

    #[gpui::test]
    fn the_switch_off_records_nothing(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = crate::settings::UiSettings::default();
        settings.prompt_library = false;
        cx.update(|cx| crate::settings::init(settings, dir.path().to_path_buf(), cx));
        let store = cx.update(|cx| init(dir.path(), cx));
        cx.update(|cx| {
            assert!(!available(cx));
            record_sent(sent("not kept", "a"), cx);
        });
        cx.run_until_parked();
        assert!(!store::path(dir.path()).exists());
        drop(store);
    }

    #[gpui::test]
    fn a_send_during_the_first_read_is_not_lost(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            crate::settings::init(
                crate::settings::UiSettings::default(),
                dir.path().to_path_buf(),
                cx,
            )
        });
        let store = cx.update(|cx| init(dir.path(), cx));
        cx.update(|cx| record_sent(sent("before", "a"), cx));
        store.update(cx, |store, cx| store.ensure_loaded(cx));
        cx.update(|cx| record_sent(sent("during", "a"), cx));
        cx.run_until_parked();
        let texts: Vec<String> = store.read_with(cx, |store, _| {
            store
                .library()
                .prompts()
                .iter()
                .map(|p| p.text.clone())
                .collect()
        });
        assert_eq!(texts, ["during", "before"]);
        // Clear keeps a star; Undo of a remove brings the prompt back.
        let id = store::prompt_id("before");
        store.update(cx, |store, cx| {
            store.set_starred(&id, true, cx);
            let removed = store.remove(&store::prompt_id("during"), cx).unwrap();
            store.restore(removed, cx);
            store.clear(cx);
        });
        cx.run_until_parked();
        let left: Vec<(String, bool)> = store.read_with(cx, |store, _| {
            store
                .library()
                .prompts()
                .iter()
                .map(|p| (p.text.clone(), p.starred))
                .collect()
        });
        assert_eq!(left, [("before".to_string(), true)]);
        // The file says the same after a fresh read.
        let library = store::load(&store::path(dir.path()), CAP).unwrap();
        assert_eq!(library.len(), 1);
        assert!(library.prompts()[0].starred);
    }
}
