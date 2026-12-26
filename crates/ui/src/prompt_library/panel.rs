//! The prompt library's panel: a search over a list of sent prompts with a
//! preview of the selected one, centered over the window in the command
//! palette's own card, scrim and footer (`shell::command_palette`). Starred
//! prompts list first. Enter (or Insert, or a double click) puts the prompt
//! into the draft of the composer that opened it, at the caret, with its
//! attachments; nothing is sent.
//!
//! Prompts show the way the conversation shows a sent message: images,
//! files, commands and skills as chips, never their link markup.
//!
//! The panel owns no data: it searches [`super::PromptLibraryStore`] and
//! reads session titles and project names from [`AppState`] as it lists.
//! The selected prompt's attachments are read back while it is selected
//! ([`crate::composer::library_read_back`]), so the preview can say whether
//! Insert will bring them back, and Insert hands over what was read.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Datelike as _, Local, TimeZone as _};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    ScrollHandle, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*, px,
};

use super::store::{self, Filter, Prompt};
use super::{LoadState, PromptLibraryStore};
use crate::composer::{ComposerInput, ComposerInputEvent, LibraryReadBack, SentMentionSpan};
use crate::icons::{self, icon};
use crate::popover;
use crate::state::AppState;
use crate::theme::Theme;

/// The palette's card, wider: the list and the preview sit side by side.
const CARD_WIDTH: f32 = 780.0;
/// Below this card width the preview goes under the list.
const SIDE_BY_SIDE_MIN_WIDTH: f32 = 600.0;
const ROW_HEIGHT: f32 = 46.0;
const LIST_FRACTION: f32 = 0.44;
/// How long a prompt stays selected before its attachments are read, so
/// arrowing through the list doesn't read each one.
const READ_DELAY: Duration = Duration::from_millis(150);

/// Key context of the panel; `Mod+S` stars inside it.
pub const KEY_CONTEXT: &str = "PromptLibrary";

gpui::actions!(prompt_library, [ToggleStar]);

/// Bindings scoped to the panel (from `shell::apply_keymap`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([gpui::KeyBinding::new(
        &crate::settings::platform_combo("mod-s"),
        ToggleStar,
        Some(KEY_CONTEXT),
    )]);
}

pub enum PromptLibraryEvent {
    /// Put this prompt into the draft at the caret, and close. `read`: its
    /// attachments as the panel read them back, when it got to.
    Insert {
        prompt: Prompt,
        read: Option<LibraryReadBack>,
    },
    /// Close without inserting.
    Dismiss,
}

/// The selected prompt's attachments, read back.
enum Reading {
    Reading,
    Done(LibraryReadBack),
}

/// One listed prompt: its id and where it sits in the library. What the
/// row shows is worked out only for the rows on screen ([`RowView`]).
#[derive(Debug, Clone)]
struct Row {
    id: String,
    ix: usize,
}

/// What a row on screen draws.
#[derive(Debug, Clone)]
struct RowView {
    id: String,
    /// The prompt on one line, chips as their labels ([`chip_view`]).
    line: SharedString,
    spans: Vec<SentMentionSpan>,
    meta: SharedString,
    starred: bool,
    attachments: u32,
}

/// What a search was run for; a new search only when it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SearchKey {
    query: String,
    this_project: bool,
    revision: u64,
    load: LoadState,
}

pub struct PromptLibraryPanel {
    state: Entity<AppState>,
    store: Entity<PromptLibraryStore>,
    search: Entity<ComposerInput>,
    focus: FocusHandle,
    /// The composer's project, for the "This project" switch.
    project: Option<String>,
    this_project: bool,
    selected: Option<String>,
    rows: Rc<Vec<Row>>,
    /// Titles and project names as of the last search.
    labels: Rc<Labels>,
    /// The library's texts in lowercase ([`store::fold`]), for the revision
    /// it was made from. Dropped with the panel.
    folded: (u64, Vec<String>),
    searched: Option<SearchKey>,
    list_scroll: UniformListScrollHandle,
    preview_scroll: ScrollHandle,
    focus_pending: bool,
    /// The selected prompt's attachments: which prompt, and how far.
    reading: Option<(String, Reading)>,
    _read: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PromptLibraryEvent> for PromptLibraryPanel {}

impl Focusable for PromptLibraryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A prompt as the conversation shows it: the text with each chip (image,
/// file, command, skill) as its label, and the chips' spans in it.
/// `one_line` puts it on one line, for a row: line breaks become spaces of
/// the same size, so the spans still line up.
fn chip_view(raw: &str, one_line: bool) -> (String, Vec<SentMentionSpan>) {
    let (text, spans) =
        crate::composer::library_chips(raw).unwrap_or_else(|| (raw.to_owned(), Vec::new()));
    if one_line {
        (text.replace(['\r', '\n'], " "), spans)
    } else {
        (text, spans)
    }
}

/// The preview's line about the selected prompt's attachments.
fn attachments_note(count: u32, reading: Option<&Reading>, session_gone: bool) -> Option<String> {
    let count = count as usize;
    if count == 0 {
        return None;
    }
    let them = if count == 1 { "it" } else { "them" };
    let things = if count == 1 {
        "1 attachment".to_owned()
    } else {
        format!("{count} attachments")
    };
    Some(match reading {
        None | Some(Reading::Reading) => format!("Sent with {things}. Reading {them} back…"),
        Some(Reading::Done(read)) => match read.read() {
            n if n == count => format!("Sent with {things}. Insert brings {them} back."),
            0 if session_gone && read.unknown > 0 => format!(
                "Sent with {things}, which went with the session. Insert brings back the text."
            ),
            0 => format!(
                "Sent with {things}, which can’t be read any more: gone from the computer that \
                 had {them}, or it isn’t connected. Insert brings back the text."
            ),
            n => format!(
                "Sent with {things}. {n} can still be read; Insert brings those back with the \
                 text."
            ),
        },
    })
}

/// "14:05" today, "Yesterday", "Nov 12" this year, "Nov 12, 2025" before.
pub fn short_date(sent_at: i64, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(sent_at).single() else {
        return String::new();
    };
    let (day, today) = (at.date_naive(), now.date_naive());
    if day == today {
        at.format("%H:%M").to_string()
    } else if today.pred_opt() == Some(day) {
        "Yesterday".to_owned()
    } else if day.year() == today.year() {
        at.format("%b %-d").to_string()
    } else {
        at.format("%b %-d, %Y").to_string()
    }
}

/// "Nov 12, 2026 at 14:05", for the preview.
fn full_date(sent_at: i64) -> String {
    Local
        .timestamp_millis_opt(sent_at)
        .single()
        .map(|at| at.format("%b %-d, %Y at %H:%M").to_string())
        .unwrap_or_default()
}

/// Session titles and project names as the list shows them: today's when
/// the session or project is still here, the one saved with the prompt when
/// it's gone.
#[derive(Default)]
struct Labels {
    /// The session list has arrived; before it, no session counts as gone.
    synced: bool,
    chats: HashMap<String, Option<String>>,
    projects: HashMap<String, String>,
}

impl Labels {
    fn new(state: &AppState) -> Self {
        Self {
            synced: state.chats_synced,
            chats: state
                .chats
                .iter()
                .map(|chat| (chat.id.clone(), chat.title.clone()))
                .collect(),
            projects: state
                .spaces
                .iter()
                .map(|space| (space.id.clone(), space.display_name().to_owned()))
                .collect(),
        }
    }

    fn alive(&self, chat_id: &str) -> bool {
        !self.synced || self.chats.contains_key(chat_id)
    }

    fn session(&self, prompt: &Prompt) -> String {
        prompt
            .chat_id
            .as_ref()
            .and_then(|id| self.chats.get(id).cloned().flatten())
            .or_else(|| prompt.session_title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Untitled session".to_owned())
    }

    fn project(&self, prompt: &Prompt) -> Option<String> {
        prompt
            .project_id
            .as_ref()
            .and_then(|id| self.projects.get(id).cloned())
            .or_else(|| prompt.project_name.clone())
    }

    /// "Session · project", what a search matches besides the prompt.
    fn line(&self, prompt: &Prompt) -> String {
        match self.project(prompt) {
            Some(project) => format!("{} · {project}", self.session(prompt)),
            None => self.session(prompt),
        }
    }
}

impl PromptLibraryPanel {
    pub fn new(
        state: Entity<AppState>,
        store: Entity<PromptLibraryStore>,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        store.update(cx, |store, cx| store.ensure_loaded(cx));
        let search =
            cx.new(|cx| ComposerInput::with_context("Search your prompts…", "PaletteSearch", cx));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, search, event, cx| {
                // A new query starts at the top. One already searched for
                // (set by a hook that also picked a row) keeps its row.
                let searched = this
                    .searched
                    .as_ref()
                    .is_some_and(|key| key.query == search.read(cx).text());
                if matches!(event, ComposerInputEvent::Edited) && !searched {
                    this.selected = None;
                    this.list_scroll
                        .scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }
            }),
        ];
        Self {
            state,
            store,
            search,
            focus: cx.focus_handle(),
            project,
            this_project: false,
            selected: None,
            rows: Rc::default(),
            labels: Rc::default(),
            folded: (u64::MAX, Vec::new()),
            searched: None,
            list_scroll: UniformListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            focus_pending: true,
            reading: None,
            _read: None,
            _subscriptions: subscriptions,
        }
    }

    /// Start reading the selected prompt's attachments back, once it has
    /// stayed selected for a moment. A prompt without any reads nothing.
    fn read_selected(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.selected_prompt(cx).cloned() else {
            return;
        };
        if prompt.attachments == 0
            || self
                .reading
                .as_ref()
                .is_some_and(|(id, _)| *id == prompt.id)
        {
            return;
        }
        self.reading = Some((prompt.id.clone(), Reading::Reading));
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            self.reading = Some((
                prompt.id.clone(),
                Reading::Done(LibraryReadBack {
                    items: Vec::new(),
                    unknown: prompt.attachments as usize,
                }),
            ));
            return;
        };
        let local = state.local_device_id.clone();
        let host = prompt.chat_id.as_ref().and_then(|id| {
            state
                .chats
                .iter()
                .find(|chat| &chat.id == id)
                .map(|chat| chat.device_id.clone())
        });
        self._read = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READ_DELAY).await;
            let executor = cx.background_executor().clone();
            let id = prompt.id.clone();
            let read =
                crate::composer::library_read_back(engine, executor, prompt, local, host).await;
            this.update(cx, |panel, cx| {
                if panel
                    .reading
                    .as_ref()
                    .is_some_and(|(reading, _)| *reading == id)
                {
                    panel.reading = Some((id, Reading::Done(read)));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Search again if the query, the switch or the library changed.
    fn refresh_rows(&mut self, cx: &App) {
        let store = self.store.read(cx);
        let key = SearchKey {
            query: self.search.read(cx).text().to_string(),
            this_project: self.this_project,
            revision: store.revision(),
            load: store.load_state().clone(),
        };
        if self.searched.as_ref() == Some(&key) {
            return;
        }
        let labels = Labels::new(self.state.read(cx));
        let library = store.library();
        if self.folded.0 != key.revision {
            self.folded = (key.revision, store::fold(library, super::visible_text));
        }
        let filter = Filter {
            query: key.query.clone(),
            project: self.project.clone().filter(|_| self.this_project),
        };
        // Typing more of the query only narrows what matched before.
        let narrows = self.searched.as_ref().is_some_and(|last| {
            last.revision == key.revision
                && last.this_project == key.this_project
                && last.load == key.load
                && key.query.starts_with(last.query.as_str())
        });
        let within: Option<Vec<usize>> =
            narrows.then(|| self.rows.iter().map(|row| row.ix).collect());
        let rows = store::search(
            library,
            &self.folded.1,
            &filter,
            within.as_deref(),
            |id| labels.alive(id),
            |p| labels.line(p),
        )
        .into_iter()
        .map(|ix| Row {
            id: library.prompts()[ix].id.clone(),
            ix,
        })
        .collect();
        self.rows = Rc::new(rows);
        self.labels = Rc::new(labels);
        self.searched = Some(key);
    }

    /// What `row` shows, from the library as it is now.
    fn row_view(&self, row: &Row, now: DateTime<Local>, cx: &App) -> Option<RowView> {
        let prompt = self.store.read(cx).library().prompts().get(row.ix)?;
        (prompt.id == row.id).then(|| {
            let (line, spans) = chip_view(&prompt.text, true);
            RowView {
                id: prompt.id.clone(),
                line: line.into(),
                spans,
                meta: format!(
                    "{} · {}",
                    self.labels.line(prompt),
                    short_date(prompt.sent_at, now)
                )
                .into(),
                starred: prompt.starred,
                attachments: prompt.attachments,
            }
        })
    }

    fn selected_index(&self) -> Option<usize> {
        match &self.selected {
            Some(id) => self.rows.iter().position(|row| &row.id == id).or(
                // The selected prompt left the list (removed, filtered out).
                (!self.rows.is_empty()).then_some(0),
            ),
            None => (!self.rows.is_empty()).then_some(0),
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(ix) {
            self.selected = Some(row.id.clone());
            self.list_scroll
                .scroll_to_item(ix, gpui::ScrollStrategy::Nearest);
            self.preview_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
            cx.notify();
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let current = self.selected_index().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, self.rows.len() as isize - 1) as usize;
        self.select(next, cx);
    }

    fn selected_prompt<'a>(&self, cx: &'a App) -> Option<&'a Prompt> {
        let ix = self.selected_index()?;
        let id = &self.rows.get(ix)?.id;
        self.store.read(cx).library().get(id)
    }

    fn insert_selected(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.selected_prompt(cx).cloned() else {
            return;
        };
        let read = match self.reading.take() {
            Some((id, Reading::Done(read))) if id == prompt.id => Some(read),
            _ => None,
        };
        cx.emit(PromptLibraryEvent::Insert { prompt, read });
    }

    fn toggle_star(&mut self, id: String, cx: &mut Context<Self>) {
        let on = !self
            .store
            .read(cx)
            .library()
            .get(&id)
            .is_some_and(|p| p.starred);
        self.store
            .update(cx, |store, cx| store.set_starred(&id, on, cx));
    }

    fn remove(&mut self, id: String, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let Some(removed) = store.update(cx, |store, cx| store.remove(&id, cx)) else {
            return;
        };
        crate::toast::show_undo(
            cx,
            crate::toast::ToastKind::Info,
            "Removed from the prompt library.",
            move |_, cx| {
                let removed = removed.clone();
                store.update(cx, |store, cx| store.restore(removed, cx));
            },
        );
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if modifiers.secondary() || modifiers.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.step(-1, cx),
            "down" => self.step(1, cx),
            "pageup" => self.step(-8, cx),
            "pagedown" => self.step(8, cx),
            "enter" => self.insert_selected(cx),
            "escape" => cx.emit(PromptLibraryEvent::Dismiss),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_row(
        &mut self,
        ix: usize,
        row: &RowView,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id.clone();
        let star_id = row.id.clone();
        let star_tint = if row.starred {
            theme.warning
        } else {
            theme.text_faint
        };
        let star = div()
            .id(("prompt-library-star", ix))
            .flex_none()
            .size(px(24.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(if row.starred { "Unstar" } else { "Star" })
            .hover(|s| s.bg(crate::theme::hairline(0.08)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_star(star_id.clone(), cx);
            }))
            .child(
                icon(if row.starred {
                    icons::STAR_BOLD
                } else {
                    icons::STAR
                })
                .size(px(14.0))
                .text_color(star_tint),
            );
        let meta = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .min_w_0()
            .text_size(crate::typography::ui_rems(11.5))
            .text_color(theme.text_muted)
            .when(row.attachments > 0, |el| {
                el.child(
                    icon(icons::PAPERCLIP)
                        .size(px(11.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
            })
            .child(div().min_w_0().truncate().child(row.meta.clone()));
        popover::picker_row(
            theme,
            selected,
            false,
            format!("prompt-library-row-{}", row.id),
        )
        .id(("prompt-library-row", ix))
        .debug_selector(move || format!("prompt-library-row-{ix}"))
        .h(px(ROW_HEIGHT))
        .gap(px(6.0))
        .pl(px(4.0))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            if let Some(ix) = this.rows.iter().position(|row| row.id == id) {
                this.select(ix, cx);
            }
            if event.click_count() >= 2 {
                this.insert_selected(cx);
            }
        }))
        .child(star)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::typography::ui_rems(13.0))
                        .child(crate::composer::chip_text(
                            row.line.clone(),
                            row.spans.clone(),
                            theme,
                        )),
                )
                .child(meta),
        )
        .into_any_element()
    }

    fn render_empty(&self, theme: &Theme, cx: &App) -> AnyElement {
        let store = self.store.read(cx);
        let query = self.search.read(cx).text().trim().to_string();
        let (title, hint): (SharedString, SharedString) = match store.load_state() {
            LoadState::NotLoaded | LoadState::Loading => {
                ("Loading your prompts…".into(), "".into())
            }
            LoadState::Failed(message) => {
                ("Couldn’t open the library".into(), message.clone().into())
            }
            LoadState::Loaded if query.is_empty() && !self.this_project => (
                "No prompts yet".into(),
                "Prompts you send from this device show up here. Star the ones you reuse.".into(),
            ),
            LoadState::Loaded if self.this_project => (
                "Nothing in this project".into(),
                "Turn off “This project” to look through every project.".into(),
            ),
            LoadState::Loaded => (
                "No prompts match".into(),
                "Every word you type has to appear, in any order.".into(),
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .px(px(24.0))
            .text_center()
            .child(
                div()
                    .text_size(crate::typography::ui_rems(13.0))
                    .text_color(theme.text)
                    .child(title),
            )
            .when(!hint.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .text_color(theme.text_muted)
                        .child(hint),
                )
            })
            .into_any_element()
    }

    fn render_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.selected_prompt(cx).cloned() else {
            return div().into_any_element();
        };
        let meta = format!(
            "{} · {}",
            self.labels.line(&prompt),
            full_date(prompt.sent_at)
        );
        let session_gone = prompt
            .chat_id
            .as_deref()
            .is_some_and(|id| !self.labels.alive(id));
        let reading = self
            .reading
            .as_ref()
            .filter(|(id, _)| *id == prompt.id)
            .map(|(_, reading)| reading);
        let attachments = attachments_note(prompt.attachments, reading, session_gone);
        let (display, spans) = chip_view(&prompt.text, false);
        let (star_id, remove_id) = (prompt.id.clone(), prompt.id.clone());
        let star_label = if prompt.starred { "Unstar" } else { "Star" };
        let button = |id: &'static str, label: &str| {
            crate::settings::widgets::action_button(
                theme,
                crate::settings::widgets::ActionTone::Quiet,
            )
            .id(id)
            .min_h(px(28.0))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label.to_owned()))
            .child(SharedString::from(label.to_owned()))
        };
        let insert = crate::settings::widgets::action_button(
            theme,
            crate::settings::widgets::ActionTone::Solid,
        )
        .id("prompt-library-insert")
        .debug_selector(|| "prompt-library-insert".into())
        .min_h(px(28.0))
        .role(gpui::Role::Button)
        .aria_label("Insert into the draft")
        .on_click(cx.listener(|this, _, _, cx| this.insert_selected(cx)))
        .child("Insert");
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(8.0))
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child(meta),
            )
            .child(
                div()
                    .id("prompt-library-preview")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.preview_scroll)
                    .px(px(14.0))
                    .pb(px(10.0))
                    .text_size(crate::typography::ui_rems(13.0))
                    .line_height(crate::typography::ui_rems(19.0))
                    .text_color(theme.text)
                    .child(crate::composer::chip_text(display.into(), spans, theme)),
            )
            .when_some(attachments, |el, note| {
                el.child(
                    div()
                        .flex_none()
                        .px(px(14.0))
                        .pb(px(6.0))
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .text_size(crate::typography::ui_rems(11.5))
                        .text_color(theme.text_muted)
                        .child(
                            icon(icons::PAPERCLIP)
                                .flex_none()
                                .mt(px(2.0))
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        )
                        .child(div().flex_1().min_w_0().child(note)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(6.0))
                    .border_t_1()
                    .border_color(crate::theme::hairline(0.08))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(button("prompt-library-preview-star", star_label).on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_star(star_id.clone(), cx)),
                    ))
                    .child(button("prompt-library-remove", "Remove").on_click(
                        cx.listener(move |this, _, _, cx| this.remove(remove_id.clone(), cx)),
                    ))
                    .child(div().flex_1())
                    .child(insert),
            )
            .into_any_element()
    }

    fn render_project_switch(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.project.as_ref()?;
        let on = self.this_project;
        Some(
            div()
                .id("prompt-library-this-project")
                .debug_selector(|| "prompt-library-this-project".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .cursor_pointer()
                .role(gpui::Role::Switch)
                .aria_label("This project")
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text_muted)
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.this_project = !this.this_project;
                    this.selected = None;
                    this.focus_pending = true;
                    cx.notify();
                }))
                .child("This project")
                .child(crate::settings::widgets::toggle_switch(
                    theme,
                    on,
                    "prompt-library-this-project-switch",
                ))
                .into_any_element(),
        )
    }

    /// Fixture hooks: type a query, select a row, turn on the switch.
    #[cfg(any(test, feature = "prompt-library-fixture"))]
    pub fn fixture_set(
        &mut self,
        query: &str,
        selected: usize,
        this_project: bool,
        cx: &mut Context<Self>,
    ) {
        self.search
            .update(cx, |input, cx| input.set_text(query.to_owned(), cx));
        self.this_project = this_project;
        self.refresh_rows(cx);
        self.select(selected, cx);
    }

    /// Fixture hook: the selected prompt's upload read back (`Some` bytes
    /// of a PNG) or found gone (`None`), as if from its computer.
    #[cfg(feature = "prompt-library-fixture")]
    pub fn fixture_read_back(&mut self, png: Option<Vec<u8>>, cx: &mut Context<Self>) {
        let Some(prompt) = self.selected_prompt(cx).cloned() else {
            return;
        };
        let chip = prompt.files.first().and_then(|file| file.chip);
        let staged =
            png.map(|bytes| crate::attachments::stage_png_bytes("Image 1.png".into(), bytes));
        self.reading = Some((
            prompt.id,
            Reading::Done(LibraryReadBack {
                items: vec![(chip, staged)],
                unknown: 0,
            }),
        ));
        cx.notify();
    }

    /// The rows' first lines, in order (tests and the fixture's bench).
    #[cfg(any(test, feature = "prompt-library-fixture"))]
    pub fn listed(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        self.refresh_rows(cx);
        let now = Local::now();
        self.rows
            .iter()
            .filter_map(|row| self.row_view(row, now, cx))
            .map(|row| row.line.trim().to_string())
            .collect()
    }
}

impl Render for PromptLibraryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        self.refresh_rows(cx);
        self.read_selected(cx);
        let theme = Theme::of(cx).for_popup();
        let viewport = window.viewport_size();
        let card_width = CARD_WIDTH.min(f32::from(viewport.width) - 32.0);
        let side_by_side = card_width >= SIDE_BY_SIDE_MIN_WIDTH;
        let selected = self.selected_index();
        let list: AnyElement = if self.rows.is_empty() {
            self.render_empty(&theme, cx)
        } else {
            let rows = self.rows.clone();
            let entity = cx.entity();
            let theme = theme.clone();
            gpui::uniform_list("prompt-library-list", rows.len(), move |range, _, app| {
                entity.update(app, |this, cx| {
                    let now = Local::now();
                    range
                        .filter_map(|ix| {
                            let row = this.row_view(rows.get(ix)?, now, cx)?;
                            Some(this.render_row(ix, &row, Some(ix) == selected, &theme, cx))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .size_full()
            .p(px(popover::CARD_INSET))
            .track_scroll(&self.list_scroll)
            .into_any_element()
        };
        let preview = (!self.rows.is_empty()).then(|| self.render_preview(&theme, cx));
        let body = if side_by_side {
            div()
                .h(px(crate::shell::palette_results_height(viewport)))
                .flex()
                .flex_row()
                .child(
                    div()
                        .h_full()
                        .map(|el| {
                            if preview.is_some() {
                                el.flex_none().w(gpui::relative(LIST_FRACTION))
                            } else {
                                el.flex_1()
                            }
                        })
                        .overflow_hidden()
                        .child(list),
                )
                .when_some(preview, |el, preview| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .border_l_1()
                            .border_color(crate::theme::hairline(0.06))
                            .child(preview),
                    )
                })
        } else {
            div()
                .h(px(crate::shell::palette_results_height(viewport)))
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().overflow_hidden().child(list))
                .when_some(preview, |el, preview| {
                    el.child(
                        div()
                            .h(px(170.0))
                            .flex_none()
                            .border_t_1()
                            .border_color(crate::theme::hairline(0.06))
                            .child(preview),
                    )
                })
        };
        let shortcut = crate::settings::badge_combo(
            crate::settings::current(cx)
                .keymap
                .get(crate::settings::ShortcutId::OpenPromptLibrary),
        );
        let header_end = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.0))
            .children(self.render_project_switch(&theme, cx))
            .when(!shortcut.is_empty(), |el| {
                el.child(popover::kbd_hint(&theme, &shortcut))
            });
        let star = crate::settings::badge_combo("mod-s");
        let footer = crate::shell::palette_footer()
            .child(crate::shell::command_key_hint(&theme, "↑ ↓", "Navigate"))
            .child(crate::shell::command_key_hint(&theme, "↵", "Insert"))
            .child(crate::shell::command_key_hint(&theme, &star, "Star"))
            .child(crate::shell::command_key_hint(&theme, "Esc", "Close"))
            .when(side_by_side, |el| {
                el.child(div().flex_1()).child(
                    div()
                        .text_size(crate::typography::ui_rems(10.0))
                        .text_color(theme.text_muted)
                        .child("Prompts stay on this device."),
                )
            });
        let card = crate::shell::palette_card("prompt-library", &self.focus, viewport, &theme)
            .w(px(card_width))
            .key_context(KEY_CONTEXT)
            .role(gpui::Role::Dialog)
            .aria_label("Prompt library")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &ToggleStar, _, cx| {
                if let Some(ix) = this.selected_index()
                    && let Some(id) = this.rows.get(ix).map(|row| row.id.clone())
                {
                    this.toggle_star(id, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PromptLibraryEvent::Dismiss)))
            .child(crate::shell::palette_header(
                &theme,
                self.search.clone().into_any_element(),
                header_end,
            ))
            .child(body)
            .child(footer);
        crate::shell::palette_overlay(viewport, card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_show_chips_as_their_labels() {
        use halterio_proto::attachment_mentions::attachment_mention_link;
        let command = halterio_proto::invocation::Invocation::Command {
            name: "goal".into(),
        }
        .link();
        let raw = format!(
            "{} What is this?\nand {command} after",
            attachment_mention_link(1, None)
        );
        let (line, spans) = chip_view(&raw, true);
        let plain = line.replace('\u{a0}', " ");
        assert!(
            !line.contains("halterio-") && !line.contains('\n'),
            "{line}"
        );
        assert!(
            plain.contains("Image 1") && plain.contains("goal"),
            "{plain}"
        );
        assert_eq!(spans.len(), 2);
        assert!(spans.iter().all(|span| span.range.end <= line.len()));
        assert_eq!(
            super::super::visible_text(&raw).contains("halterio-"),
            false
        );
        // Plain text passes through.
        assert_eq!(chip_view("just text", true).0, "just text");
    }

    #[test]
    fn the_preview_says_whether_insert_brings_attachments_back() {
        let read = |items: Vec<bool>, unknown| {
            Reading::Done(LibraryReadBack {
                items: items
                    .into_iter()
                    .map(|ok| {
                        (
                            None,
                            ok.then(|| {
                                crate::attachments::stage_png_bytes("a.png".into(), vec![1])
                            }),
                        )
                    })
                    .collect(),
                unknown,
            })
        };
        assert_eq!(attachments_note(0, None, false), None);
        assert_eq!(
            attachments_note(1, Some(&Reading::Reading), false).unwrap(),
            "Sent with 1 attachment. Reading it back…"
        );
        assert_eq!(
            attachments_note(2, Some(&read(vec![true, true], 0)), false).unwrap(),
            "Sent with 2 attachments. Insert brings them back."
        );
        assert!(
            attachments_note(2, Some(&read(vec![true, false], 0)), false)
                .unwrap()
                .contains("1 can still be read")
        );
        assert!(
            attachments_note(1, Some(&read(vec![false], 0)), false)
                .unwrap()
                .contains("can’t be read any more")
        );
        assert!(
            attachments_note(1, Some(&read(vec![], 1)), true)
                .unwrap()
                .contains("went with the session")
        );
    }

    #[test]
    fn dates_read_like_a_list() {
        let now = Local.with_ymd_and_hms(2026, 11, 14, 18, 0, 0).unwrap();
        let ms = |y, m, d, h| {
            Local
                .with_ymd_and_hms(y, m, d, h, 5, 0)
                .unwrap()
                .timestamp_millis()
        };
        assert_eq!(short_date(ms(2026, 11, 14, 9), now), "09:05");
        assert_eq!(short_date(ms(2026, 11, 13, 9), now), "Yesterday");
        assert_eq!(short_date(ms(2026, 3, 2, 9), now), "Mar 2");
        assert_eq!(short_date(ms(2025, 12, 30, 9), now), "Dec 30, 2025");
    }
}
