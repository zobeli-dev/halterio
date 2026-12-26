//! The Design surface: a chat's HTML designs (`designs/**/*.html` in its
//! checkout) beside the conversation, live as the agent edits them
//! (docs/design/design-canvas.md §2). The page itself is a
//! [`DesignView`] (`crate::design`); this module keeps per-chat state, draws
//! the toolbar, lists designs, watches the checkout for live reload and
//! reports the page's console, errors, loads and picks to the engine
//! (`DesignReport`).
//!
//! Agents' requests (`WatchDesignRequests`) are hosted in `design_host.rs`
//! through [`Shell::open_design`]; picks and text edits arrive in
//! [`Shell::on_design_event`]. In comment mode a pick opens a comment box
//! next to the element that stages a design comment on the chat's composer
//! (§6). Text edits are written back to the file (or staged as a comment)
//! and the toolbar's overflow menu exports and hands off the design in
//! `design_pane/edit.rs`; the `@tweak` strip is `design_pane/tweaks.rs`.
//! The toolbar's Page | Canvas toggle switches to the project canvas, every
//! design of the project on one board (`design_pane/canvas.rs`, §9).

mod canvas;
mod edit;
mod tweaks;

use super::*;
use crate::comments::ReviewComment;
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::design::{self, BridgeMessage, DesignEvent, DesignMode, DesignView, Viewport, model};
use std::rc::Rc;

/// Live reload waits this long for a burst of writes to settle.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(150);
/// Listing bounds for `designs/`.
const MAX_LISTED_ENTRIES: usize = 2000;
const MAX_LIST_DEPTH: usize = 5;
/// The comment box over the page.
const COMMENT_BOX_WIDTH: f32 = 340.0;
const COMMENT_BOX_MARGIN: f32 = 8.0;
const COMMENT_BOX_GAP: f32 = 6.0;

/// One `DesignReport` call: the engine connection it goes to and its params.
type DesignReportCall = (crate::state::EngineHandle, serde_json::Value);
/// The checkout watcher gives up on a chat after this many failures in a
/// row that say the chat (or its checkout) is gone.
const MAX_WATCH_GONE: u32 = 5;

#[derive(Default)]
pub(super) struct DesignPane {
    chats: std::collections::HashMap<String, DesignChat>,
    /// The design picker, keyed by the chat it belongs to.
    picker: popover::Popup<String>,
    /// The toolbar's overflow menu, keyed by chat.
    overflow: popover::Popup<String>,
    /// Agents' requests (`design_host.rs`).
    pub(super) host: super::design_host::DesignHost,
    /// Project canvases, keyed by checkout (`canvas.rs`), shared by the
    /// project's chats.
    projects: std::collections::HashMap<String, canvas::ProjectCanvas>,
    /// A canvas frame's (or the board's) context menu.
    canvas_menu: popover::Popup<canvas::CanvasMenu>,
    /// `DesignReport`s waiting to be sent, one at a time and in order
    /// (`report_design`), at most `model::MAX_QUEUED_REPORTS`.
    reports: std::collections::VecDeque<DesignReportCall>,
    /// A task is sending `reports`.
    reporting: bool,
    /// The fixture serves a local folder instead of the engine.
    #[cfg(feature = "design-fixture")]
    fixture_root: Option<PathBuf>,
}

#[derive(Default)]
struct DesignChat {
    view: Option<Entity<DesignView>>,
    designs: Loadable<Vec<String>>,
    list_task: Option<Task<()>>,
    watch_task: Option<Task<()>>,
    reload_task: Option<Task<()>>,
    /// The element the user last picked (comment mode).
    last_pick: Option<design::PickMessage>,
    /// The open comment box, on the picked element.
    comment: Option<DesignComment>,
    /// The open design's `@tweak` variables.
    tweaks: tweaks::TweakStrip,
    /// Showing the project canvas instead of the page.
    canvas: bool,
    /// The project canvas this chat shares (`canvas.rs`), once shown.
    project: Option<String>,
    _view_sub: Option<Subscription>,
}

/// What a chat's checkout watcher does next.
enum WatchClient {
    Ready(crate::files::client::WorkspaceFilesClient),
    /// No engine connection (or no checkout context) yet: try again later.
    Waiting,
    /// The chat's Design state, or the chat, is gone: stop.
    Gone,
}

/// A comment being written on one element of the open design, or on a
/// whole frame of the project canvas.
struct DesignComment {
    path: String,
    anchor: CommentAnchor,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

enum CommentAnchor {
    /// An element picked in comment mode.
    Element(design::PickMessage),
    /// A canvas frame: the whole page at that viewport.
    Frame {
        project: String,
        frame: String,
        viewport: Viewport,
    },
}

impl CommentAnchor {
    /// What the staged comment cites after the file.
    fn selector(&self) -> String {
        match self {
            Self::Element(pick) => pick.selector.clone(),
            Self::Frame { viewport, .. } => canvas::frame_selector(*viewport),
        }
    }
}

impl Shell {
    /// Designs need a chat (its id addresses the checkout).
    pub(super) fn design_available(&self) -> bool {
        !self.active_chat.is_empty() && model::valid_chat_id(&self.active_chat)
    }

    /// Show the Design surface in this chat's pane.
    pub(super) fn open_design_surface(&mut self, cx: &mut Context<Self>) {
        if !self.design_available() {
            return;
        }
        let chat = self.active_chat.clone();
        self.show_design_tab(&chat, cx);
    }

    /// Open `path` (or keep the open design) in `chat_id`'s Design surface,
    /// and show that surface in the chat's pane.
    pub(super) fn open_design(
        &mut self,
        chat_id: &str,
        path: Option<&str>,
        viewport: Option<Viewport>,
        cx: &mut Context<Self>,
    ) {
        if !model::valid_chat_id(chat_id) {
            return;
        }
        self.show_design_tab(chat_id, cx);
        let view = self.ensure_design_chat(chat_id, cx);
        view.update(cx, |view, cx| match path {
            Some(path) => view.open(path, viewport, cx),
            None => {
                if let Some(viewport) = viewport {
                    view.set_viewport(viewport, cx);
                }
            }
        });
    }

    /// Add the Design tab to `key`'s pane and select it. The chat on screen
    /// shows it now; another chat's pane remembers it (open, on Design) for
    /// when the user goes there, without taking them away from this one.
    pub(super) fn show_design_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let tabs = self.right_tabs.entry(key.to_string()).or_default();
        if !tabs.contains(&RightSurface::Design) {
            tabs.push(RightSurface::Design);
        }
        self.ensure_design_chat(key, cx);
        if key == self.panel_key(cx) {
            self.set_right_active(RightSurface::Design, cx);
            self.set_surfaces_open(true, cx);
        } else {
            self.panels
                .update(key, |panel| panel.right_active = RightSurface::Design);
            self.open_surfaces_for(key, cx);
        }
        cx.notify();
    }

    fn design_source(&self, chat_id: &str, cx: &App) -> Rc<dyn design::DesignAssetSource> {
        #[cfg(feature = "design-fixture")]
        if let Some(root) = self.fixture_checkout(chat_id, cx) {
            return Rc::new(design::LocalAssetSource { root });
        }
        let _ = (chat_id, cx);
        Rc::new(design::EngineAssetSource {
            state: self.state.downgrade(),
        })
    }

    /// The fixture's stand-in checkout for a chat: its working folder.
    #[cfg(feature = "design-fixture")]
    fn fixture_checkout(&self, chat_id: &str, cx: &App) -> Option<PathBuf> {
        let root = self.design.fixture_root.clone()?;
        let cwd = self
            .state
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .and_then(|chat| chat.cwd.clone())
            .map(PathBuf::from)
            .filter(|path| path.is_dir());
        Some(cwd.unwrap_or(root))
    }

    /// The chat's view, created (with its listing and watch) on first use.
    pub(super) fn ensure_design_chat(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Entity<DesignView> {
        if let Some(view) = self.design.chats.get(chat_id).and_then(|c| c.view.clone()) {
            return view;
        }
        let source = self.design_source(chat_id, cx);
        let view = cx.new(|cx| DesignView::new(chat_id.to_string(), source, cx));
        let key = chat_id.to_string();
        let sub = cx.subscribe(&view, move |this: &mut Shell, _, event, cx| {
            this.on_design_event(&key, event, cx)
        });
        let chat = self.design.chats.entry(chat_id.to_string()).or_default();
        chat.view = Some(view.clone());
        chat._view_sub = Some(sub);
        self.list_designs(chat_id, cx);
        self.watch_designs(chat_id, cx);
        view
    }

    /// Drop the chat's view (its web view goes with it), its watcher and
    /// tasks when the tab closes or the chat is deleted or archived, and its
    /// project's canvas (with its thumbnails) when no other chat shows it.
    pub(super) fn close_design_surface(&mut self, key: &str, cx: &mut Context<Self>) {
        let project = self.design.chats.remove(key).and_then(|chat| chat.project);
        if let Some(project) = project
            && !self
                .design
                .chats
                .values()
                .any(|chat| chat.project.as_ref() == Some(&project))
            && let Some(canvas) = self.design.projects.remove(&project)
        {
            canvas.evict_thumbnails(cx);
        }
    }

    pub(super) fn design_view(&self, key: &str) -> Option<&Entity<DesignView>> {
        self.design.chats.get(key)?.view.as_ref()
    }

    pub(super) fn design_tab_title(&self, cx: &App) -> SharedString {
        let key = self.panel_key(cx);
        if self.design.chats.get(&key).is_some_and(|chat| chat.canvas) {
            return "Design · Canvas".into();
        }
        match self
            .design_view(&key)
            .and_then(|view| view.read(cx).path().map(model::design_label))
        {
            Some(label) => format!("Design · {label}").into(),
            None => "Design".into(),
        }
    }

    pub(super) fn design_loading(&self, cx: &App) -> bool {
        self.design_view(&self.panel_key(cx))
            .is_some_and(|view| view.read(cx).loading())
    }

    /// Show only the on-screen chat's page, like browser tabs. Also keeps
    /// the window (for pages rendered off screen) and the engine's request
    /// stream current. Returns whether a design page is on screen.
    pub(super) fn sync_design_presentation(
        &mut self,
        window: &Window,
        active: bool,
        dragging: bool,
        #[cfg_attr(not(target_os = "macos"), allow(unused_variables))] resize_inset: Pixels,
        #[cfg_attr(not(any(target_os = "macos", windows)), allow(unused_variables))]
        occlusion: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        self.design.host.window = Some(window.window_handle());
        self.sync_design_host(cx);
        let key = self.panel_key(cx);
        let shown = active && self.resolved_right_active(cx) == RightSurface::Design;
        let mut page_shown = false;
        for (chat, state) in &self.design.chats {
            let Some(view) = &state.view else {
                continue;
            };
            // The canvas is drawn by GPUI: the page stays hidden under it.
            let on_screen = shown && *chat == key && !state.canvas;
            page_shown |= on_screen && view.read(cx).path().is_some();
            let presentation = crate::browser::model::presentation(on_screen, dragging);
            view.update(cx, |view, cx| {
                view.set_resize_inset(resize_inset, cx);
                view.set_right_occlusion(occlusion, cx);
                view.set_presentation(presentation, cx);
            });
        }
        page_shown
    }

    pub(super) fn on_design_event(
        &mut self,
        chat_id: &str,
        event: &DesignEvent,
        cx: &mut Context<Self>,
    ) {
        let DesignEvent::Message(message) = event else {
            // Another design opened (or the page left the designs): a box
            // on the last one's element goes, and so do its tweaks.
            let open = self
                .design_view(chat_id)
                .and_then(|view| view.read(cx).design_path().map(str::to_owned));
            if self
                .design
                .chats
                .get(chat_id)
                .and_then(|chat| chat.comment.as_ref())
                .is_some_and(|comment| Some(&comment.path) != open.as_ref())
            {
                self.close_design_comment(chat_id, cx);
            }
            self.forget_stale_tweaks(chat_id, open.as_deref());
            cx.notify();
            return;
        };
        match message {
            BridgeMessage::Pick(pick) => {
                tracing::info!(chat = chat_id, selector = %pick.selector, "design element picked");
                if let Some(chat) = self.design.chats.get_mut(chat_id) {
                    chat.last_pick = Some(pick.clone());
                }
                self.open_design_comment(chat_id, pick.clone(), cx);
            }
            BridgeMessage::TextEdit(edit) => {
                tracing::info!(chat = chat_id, selector = %edit.selector, "design text edited");
                self.apply_design_text_edit(chat_id, edit.clone(), cx);
            }
            BridgeMessage::Loaded(_) => {
                // The design the view committed to, not the page's own
                // `loaded.path` (`history.pushState` can change that).
                self.load_design_tweaks(chat_id, cx);
            }
            BridgeMessage::Console(_)
            | BridgeMessage::Error(_)
            | BridgeMessage::Gesture
            | BridgeMessage::Settled(_) => {}
        }
        if let Some(mut params) = model::report_params(chat_id, message) {
            if matches!(message, BridgeMessage::Loaded(_))
                && let Some(current) = self
                    .design_view(chat_id)
                    .and_then(|view| view.read(cx).current_path().map(str::to_owned))
            {
                params["path"] = current.into();
            }
            self.report_design(params, cx);
        }
    }

    /// `DesignReport`, fire and forget: the engine keeps the console and the
    /// selection for the agent's design tools. Reports go one at a time, in
    /// the order the page sent them: the engine handles each call in its own
    /// task, so a `loaded` sent alongside the page's first console entries
    /// could otherwise land after them and wipe them.
    fn report_design(&mut self, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        // Bounded: a page logging faster than the engine takes reports
        // loses its oldest console entries, never a load or a selection.
        model::queue_report(
            &mut self.design.reports,
            (engine, params),
            model::MAX_QUEUED_REPORTS,
        );
        if self.design.reporting {
            return;
        }
        self.design.reporting = true;
        cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let next = this.design.reports.pop_front();
                    this.design.reporting = next.is_some();
                    next
                });
                let Ok(Some((engine, params))) = next else {
                    return;
                };
                if let Err(error) = engine.client().call(methods::DESIGN_REPORT, params).await {
                    tracing::debug!(%error, "design report failed");
                }
            }
        })
        .detach();
    }

    // ---- comment mode -------------------------------------------------------------

    /// A pick in comment mode: a comment box on that element, which stays
    /// outlined while the box is open.
    fn open_design_comment(
        &mut self,
        chat_id: &str,
        pick: design::PickMessage,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.design_view(chat_id).cloned() else {
            return;
        };
        let (path, mode) = {
            let view = view.read(cx);
            (view.design_path().map(str::to_owned), view.mode())
        };
        // Off a design (a linked asset), there's no file to cite.
        let Some(path) = path.filter(|_| mode == DesignMode::Comment) else {
            return;
        };
        view.update(cx, |view, _| {
            view.highlight(Some(&pick.selector));
            // The click that picked gave the page the keyboard.
            view.release_focus();
        });
        self.open_design_comment_on(
            chat_id,
            path,
            CommentAnchor::Element(pick),
            "Comment on this element…",
            cx,
        );
    }

    /// Open the comment box on `anchor` (an element, a canvas frame).
    fn open_design_comment_on(
        &mut self,
        chat_id: &str,
        path: String,
        anchor: CommentAnchor,
        placeholder: &'static str,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new(placeholder, cx));
        let key = chat_id.to_string();
        let events = cx.subscribe(&input, move |this: &mut Shell, _, event, cx| match event {
            ComposerInputEvent::Submitted => this.commit_design_comment(&key, cx),
            ComposerInputEvent::Edited => cx.notify(),
            _ => {}
        });
        let focus = input.read(cx).focus_handle(cx);
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.comment = Some(DesignComment {
                path,
                anchor,
                input,
                _events: events,
            });
        }
        if let Some(window) = self.design.host.window {
            cx.defer(move |cx| {
                let _ = cx.update_window(window, |_, window, cx| window.focus(&focus, cx));
            });
        }
        cx.notify();
    }

    /// Stage the box's comment on the chat's composer (empty: just close).
    fn commit_design_comment(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(comment) = self.close_design_comment(chat_id, cx) else {
            return;
        };
        let body = comment.input.read(cx).text().trim().to_string();
        if body.is_empty() {
            return;
        }
        let staged = ReviewComment::design(comment.path, comment.anchor.selector(), body);
        self.state.update(cx, |state, cx| {
            state.add_review_comment(chat_id, staged);
            cx.notify();
        });
    }

    fn close_design_comment(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<DesignComment> {
        let comment = self.design.chats.get_mut(chat_id)?.comment.take()?;
        if let Some(view) = self.design_view(chat_id) {
            view.read(cx).highlight(None);
        }
        cx.notify();
        Some(comment)
    }

    fn commit_active_design_comment(&mut self, cx: &mut Context<Self>) {
        let key = self.panel_key(cx);
        self.commit_design_comment(&key, cx);
    }

    fn cancel_active_design_comment(&mut self, cx: &mut Context<Self>) {
        let key = self.panel_key(cx);
        self.close_design_comment(&key, cx);
    }

    /// The open comment box, floated next to its element in GPUI's overlay
    /// plane (deferred draws paint above native pages, and take the
    /// pointer while they're up, so the page can't be clicked under it).
    fn render_design_comment(
        &mut self,
        key: &str,
        view: &Entity<DesignView>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (mode, presented, geometry) = {
            let view = view.read(cx);
            (view.mode(), view.presented(), view.geometry())
        };
        let on_canvas = self.design.chats.get(key)?.canvas;
        let comment = self.design.chats.get(key)?.comment.as_ref()?;
        let (target, area) = match &comment.anchor {
            CommentAnchor::Element(pick) => {
                if mode != DesignMode::Comment || on_canvas {
                    self.close_design_comment(key, cx);
                    return None;
                }
                let geometry = geometry.filter(|_| presented)?;
                (geometry.page_to_window(pick.rect), geometry.area)
            }
            CommentAnchor::Frame { project, frame, .. } => {
                if !on_canvas {
                    self.close_design_comment(key, cx);
                    return None;
                }
                self.canvas_frame_window_rect(project, frame)?
            }
        };
        let comment = self.design.chats.get(key)?.comment.as_ref()?;
        let theme = Theme::of(cx).clone();
        let width = COMMENT_BOX_WIDTH
            .min(f32::from(area.size.width) - 2.0 * COMMENT_BOX_MARGIN)
            .max(200.0);
        // The draft card plus the card's border.
        let height = crate::comments::DRAFT_CARD_HEIGHT + 2.0;
        let (x, y) = model::comment_box_origin(
            (
                f32::from(target.origin.x),
                f32::from(target.origin.y),
                f32::from(target.size.width),
                f32::from(target.size.height),
            ),
            (width, height),
            (
                f32::from(area.origin.x),
                f32::from(area.origin.y),
                f32::from(area.size.width),
                f32::from(area.size.height),
            ),
            COMMENT_BOX_MARGIN,
            COMMENT_BOX_GAP,
        );
        let location = ReviewComment::design(
            comment.path.clone(),
            comment.anchor.selector(),
            String::new(),
        )
        .location();
        let input = comment.input.clone();
        let empty = input.read(cx).text().trim().is_empty();
        let draft = crate::comment_ui::render_comment_draft_at(
            location.into(),
            input,
            false,
            &theme,
            cx,
            Self::cancel_active_design_comment,
            Self::commit_active_design_comment,
            None,
        );
        // Opaque, unlike menus: a translucent card over a light page washes
        // the text out.
        let card = div()
            .id("design-comment-box")
            .w(px(width))
            .rounded(px(popover::CARD_RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(gpui::Hsla {
                a: 1.0,
                ..theme.surface_raised
            })
            .text_color(theme.text)
            .occlude()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                // A click elsewhere drops an empty box; written text stays.
                if empty {
                    this.cancel_active_design_comment(cx);
                }
            }))
            .child(draft);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(x), px(y)))
                    .child(card),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    // ---- listing and live reload ------------------------------------------------

    fn list_designs(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        if chat.designs.ready().is_none() {
            chat.designs = Loadable::Loading;
        }
        let key = chat_id.to_string();
        #[cfg(feature = "design-fixture")]
        if let Some(root) = self.fixture_checkout(chat_id, cx) {
            let designs = model::filter_designs(
                local_files(&root.join(model::DESIGNS_DIR), &root)
                    .iter()
                    .map(String::as_str),
            );
            self.designs_listed(&key, Ok(designs), cx);
            return;
        }
        let state = self.state.read(cx);
        let client =
            state
                .engine()
                .cloned()
                .zip(crate::files::client::FilesRequestContext::for_chat(
                    state, chat_id,
                ));
        let Some((engine, context)) = client else {
            self.designs_listed(
                &key,
                Err("Halterio isn’t connected to this chat’s device.".into()),
                cx,
            );
            return;
        };
        let client = crate::files::client::WorkspaceFilesClient::new(engine, context);
        let task = cx.spawn(async move |this, cx| {
            let result = list_design_files(&client).await;
            let _ = this.update(cx, |this, cx| this.designs_listed(&key, result, cx));
        });
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.list_task = Some(task);
        }
    }

    fn designs_listed(
        &mut self,
        chat_id: &str,
        result: Result<Vec<String>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        chat.list_task = None;
        match result {
            Ok(designs) => {
                // Nothing open yet: show the first design.
                if let Some(view) = chat.view.clone()
                    && view.read(cx).path().is_none()
                    && let Some(first) = designs.first().cloned()
                {
                    view.update(cx, |view, cx| view.open(&first, None, cx));
                }
                chat.designs = Loadable::Ready(designs.clone());
                self.canvas_designs_listed(chat_id, &designs, cx);
            }
            Err(error) => chat.designs = Loadable::Error(error),
        }
        cx.notify();
    }

    fn watch_designs(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let key = chat_id.to_string();
        #[cfg(feature = "design-fixture")]
        if let Some(root) = self.fixture_checkout(chat_id, cx) {
            // Poll the folder's modification times (no engine in the fixture).
            let task = cx.spawn(async move |this, cx| {
                let mut last = local_signature(&root);
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let now = local_signature(&root);
                    if now != last {
                        let changed = changed_paths(&last, &now);
                        last = now;
                        if this
                            .update(cx, |this, cx| {
                                this.designs_changed(&key, &changed, false, cx)
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
            if let Some(chat) = self.design.chats.get_mut(chat_id) {
                chat.watch_task = Some(task);
            }
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let mut gone = 0;
            loop {
                // The engine connection as it is now: a reconnect replaces it.
                let client = match this.update(cx, |this, cx| this.design_watch_client(&key, cx)) {
                    Ok(WatchClient::Ready(client)) => Some(client),
                    Ok(WatchClient::Waiting) => None,
                    Ok(WatchClient::Gone) | Err(_) => return,
                };
                if let Some(client) = client {
                    match client.watch().await {
                        Ok(mut frames) => {
                            gone = 0;
                            while let Some(value) = frames.recv().await {
                                let Ok(frame) = serde_json::from_value::<
                                    halterio_proto::WorkspaceFileChanges,
                                >(value) else {
                                    continue;
                                };
                                let mut changed: Vec<String> = Vec::new();
                                for change in frame.changes {
                                    changed.extend(change.old_path);
                                    changed.push(change.path);
                                }
                                if this
                                    .update(cx, |this, cx| {
                                        this.designs_changed(
                                            &key,
                                            &changed,
                                            frame.resync_required,
                                            cx,
                                        )
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        Err(error) => {
                            let text = error.to_string().to_ascii_lowercase();
                            if [
                                "not found",
                                "unknown chat",
                                "no such chat",
                                "does not exist",
                            ]
                            .iter()
                            .any(|needle| text.contains(needle))
                            {
                                gone += 1;
                                if gone >= MAX_WATCH_GONE {
                                    tracing::debug!(chat = %key, %error, "design watch stopped");
                                    return;
                                }
                            }
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        });
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.watch_task = Some(task);
        }
    }

    /// What the checkout watcher for `chat_id` should do now.
    fn design_watch_client(&self, chat_id: &str, cx: &App) -> WatchClient {
        let state = self.state.read(cx);
        if !self.design.chats.contains_key(chat_id)
            || (state.chats_synced && !state.chats.iter().any(|chat| chat.id == chat_id))
        {
            return WatchClient::Gone;
        }
        match state
            .engine()
            .cloned()
            .zip(crate::files::client::FilesRequestContext::for_chat(
                state, chat_id,
            )) {
            Some((engine, context)) => WatchClient::Ready(
                crate::files::client::WorkspaceFilesClient::new(engine, context),
            ),
            None => WatchClient::Waiting,
        }
    }

    fn designs_changed(
        &mut self,
        chat_id: &str,
        changed: &[String],
        resync: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.design.chats.get_mut(chat_id) else {
            return;
        };
        let open = chat
            .view
            .as_ref()
            .and_then(|view| view.read(cx).path().map(str::to_owned));
        let reload = resync
            || changed
                .iter()
                .any(|path| model::change_reloads(path, open.as_deref()));
        let relist = resync || changed.iter().any(|path| model::change_relists(path));
        if reload && let Some(view) = chat.view.clone() {
            chat.reload_task = Some(cx.spawn(async move |_, cx| {
                cx.background_executor().timer(RELOAD_DEBOUNCE).await;
                view.update(cx, |view, cx| view.reload(cx));
            }));
        }
        if relist {
            self.list_designs(chat_id, cx);
        }
        self.canvas_files_changed(chat_id, changed, resync, cx);
    }

    // ---- rendering ------------------------------------------------------------------

    fn close_design_picker(&mut self, cx: &mut Context<Self>) {
        if self.design.picker.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.design.picker);
            cx.notify();
        }
    }

    pub(super) fn render_design_surface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let key = self.panel_key(cx);
        if !self.design_available() {
            return design_note(
                &theme,
                Some("Design"),
                "Open a session to see the designs its agent makes.",
                None,
            );
        }
        let view = self.ensure_design_chat(&key, cx);
        if self.design.chats[&key].canvas {
            let project = self.ensure_project_canvas(&key, cx);
            let toolbar = self.render_canvas_toolbar(&key, project.as_deref(), cx);
            let body = match &project {
                Some(project) => self.render_design_canvas(&key, project, cx),
                None => design_note(
                    &theme,
                    Some("Couldn’t open the canvas"),
                    "Halterio isn’t connected to this chat’s device.",
                    None,
                ),
            };
            let comment_box = self.render_design_comment(&key, &view, cx);
            return div()
                .id("design-surface")
                .size_full()
                .flex()
                .flex_col()
                .child(toolbar)
                .child(div().flex_1().min_h_0().child(body))
                .children(comment_box)
                .into_any_element();
        }
        let chat = &self.design.chats[&key];
        let designs = chat.designs.clone();
        let (path, off_design, viewport, mode) = {
            let view = view.read(cx);
            (
                view.path().map(str::to_owned),
                view.off_design().map(str::to_owned),
                view.viewport(),
                view.mode(),
            )
        };
        let toolbar =
            self.render_design_toolbar(&key, &view, &designs, path.as_deref(), viewport, mode, cx);
        // Off a design, nothing is tweaked: the hint says why.
        let strip = match (&path, &off_design) {
            (Some(_), None) => self.render_tweak_strip(&key, cx),
            (Some(design), Some(shown)) => {
                Some(self.render_off_design_hint(&key, design, shown, cx))
            }
            _ => None,
        };
        let comment_box = self.render_design_comment(&key, &view, cx);
        let empty = matches!(&designs, Loadable::Ready(list) if list.is_empty());
        let body: AnyElement = if path.is_some() {
            view.into_any_element()
        } else if empty {
            design_note(
                &theme,
                Some("No designs yet"),
                "Designs are HTML files the agent writes under designs/ in this session’s \
                 checkout. They show here, and update live as the agent works.",
                Some("Try /design-canvas a pricing page with three plans"),
            )
        } else if let Loadable::Error(error) = &designs {
            design_note(&theme, Some("Couldn’t list designs"), error, None)
        } else {
            design_note(&theme, None, "Looking for designs…", None)
        };
        div()
            .id("design-surface")
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .children(strip)
            .child(div().flex_1().min_h_0().child(body))
            .children(comment_box)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_design_toolbar(
        &mut self,
        key: &str,
        view: &Entity<DesignView>,
        designs: &Loadable<Vec<String>>,
        path: Option<&str>,
        viewport: Viewport,
        mode: DesignMode,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::of(cx).clone();
        let muted = theme.text_muted;
        let accent = theme.accent;
        let picker_open = self.design.picker.get().is_some_and(|owner| owner == key);
        let label = path
            .map(model::design_label)
            .unwrap_or_else(|| "No design".into());
        let owner = key.to_string();
        let mut trigger = div()
            .id("design-picker")
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .min_w_0()
            .flex_1()
            .px(px(6.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("Choose a design")
            .tab_index(0)
            .focus_visible(move |s| s.border_2().border_color(accent))
            .hover(|s| s.bg(crate::theme::wash(0.10)))
            .when(picker_open, |el| el.bg(crate::theme::wash(0.10)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.design.picker.note_trigger_press();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.design.picker.take_press_was_open() {
                    this.close_design_picker(cx);
                } else {
                    this.design.picker.open(owner.clone());
                    this.list_designs(&owner, cx);
                    cx.notify();
                }
            }))
            .child(
                icon(icons::WIDGET)
                    .size(px(crate::surface_chrome::ICON_SIZE))
                    .flex_none()
                    .text_color(muted),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if path.is_some() { theme.text } else { muted })
                    .child(SharedString::from(label)),
            )
            .child(
                icon(icons::ALT_ARROW_DOWN)
                    .size(px(11.0))
                    .flex_none()
                    .text_color(muted),
            );
        if picker_open {
            let closing = self.design.picker.closing_since();
            let mut rows = div().flex().flex_col().gap(px(2.0));
            match designs {
                Loadable::Ready(list) if !list.is_empty() => {
                    for (ix, design) in list.iter().enumerate() {
                        let selected = path == Some(design.as_str());
                        let target = design.clone();
                        let owner = key.to_string();
                        rows = rows.child(
                            popover::menu_row(
                                &theme,
                                selected,
                                SharedString::from(format!("design-row-{ix}")),
                            )
                            .id(("design-picker-row", ix))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_design(&owner, Some(&target), None, cx);
                                this.close_design_picker(cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(model::design_label(design))),
                            )
                            .when(selected, |el| {
                                el.child(
                                    icon(icons::CHECK)
                                        .size(px(12.0))
                                        .flex_none()
                                        .text_color(muted),
                                )
                            }),
                        );
                    }
                }
                Loadable::Ready(_) => {
                    rows = rows.child(menu_note(&theme, "No designs in designs/ yet"));
                }
                Loadable::Error(error) => {
                    rows = rows.child(menu_note(&theme, error));
                }
                Loadable::Idle | Loadable::Loading => {
                    rows = rows.child(menu_note(&theme, "Looking for designs…"));
                }
            }
            let menu = popover::popover_card(&theme)
                .w(px(240.0))
                .max_h(px(360.0))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_design_picker(cx)))
                .child(rows)
                .into_any_element();
            trigger = trigger.relative().child(popover::anchored_menu_below_gap(
                "design-picker-menu",
                menu,
                closing,
                6.0,
            ));
        }

        let segment = |id: SharedString, selected: bool| {
            div()
                .id(id)
                .h_full()
                .min_w(px(22.0))
                .px(px(6.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_selected(selected)
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(if selected { theme.text } else { muted })
                .when(selected, |el| el.bg(crate::theme::wash(0.12)))
                .when(!selected, |el| el.hover(|s| s.bg(crate::theme::wash(0.06))))
        };
        let group = || {
            div()
                .h(px(crate::surface_chrome::CONTROL_SIZE))
                .flex_none()
                .p(px(2.0))
                .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
                .bg(crate::theme::ink(0.035))
                .flex()
                .items_center()
                .gap(px(1.0))
        };
        let simple = self.simple_ui();
        let mut viewports = group();
        // The simpler interface: one width button that steps through the
        // presets, in place of a button for each.
        if simple {
            let next = Viewport::PRESETS
                .iter()
                .position(|preset| *preset == viewport)
                .map_or(Viewport::PRESETS[0], |ix| {
                    Viewport::PRESETS[(ix + 1) % Viewport::PRESETS.len()]
                });
            let target = view.clone();
            let tip: SharedString =
                format!("{} · click for {}", viewport.description(), next.description()).into();
            viewports = viewports.child(
                segment("design-viewport-cycle".into(), false)
                    .aria_label(tip.clone())
                    .tooltip(crate::settings::widgets::text_tooltip(tip))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        target.update(cx, |view, cx| view.set_viewport(next, cx));
                    }))
                    .child(SharedString::from(viewport.label().to_string())),
            );
        }
        for preset in Viewport::PRESETS.into_iter().filter(|_| !simple) {
            let target = view.clone();
            viewports = viewports.child(
                segment(
                    format!("design-viewport-{}", preset.label()).into(),
                    viewport == preset,
                )
                .aria_label(preset.description())
                .tooltip(crate::settings::widgets::text_tooltip(preset.description()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    target.update(cx, |view, cx| view.set_viewport(preset, cx));
                }))
                .child(preset.label()),
            );
        }
        let mut modes = group();
        for candidate in DesignMode::ALL {
            let glyph = match candidate {
                DesignMode::Browse => icons::EYE,
                DesignMode::Comment => icons::CHAT_ROUND_LINE,
                DesignMode::Edit => icons::PEN,
            };
            let target = view.clone();
            let selected = mode == candidate;
            modes = modes.child(
                segment(
                    format!("design-mode-{}", candidate.as_js()).into(),
                    selected,
                )
                .aria_label(candidate.label())
                .tooltip(crate::settings::widgets::text_tooltip(candidate.label()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    target.update(cx, |view, cx| view.set_mode(candidate, cx));
                }))
                .child(icon(glyph).size(px(13.0)).text_color(if selected {
                    theme.text
                } else {
                    muted
                })),
            );
        }
        let reload_target = view.clone();
        let reload = div()
            .id("design-reload")
            .size(px(crate::surface_chrome::CONTROL_SIZE))
            .flex_none()
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("Reload")
            .hover(|s| s.bg(crate::theme::wash(0.10)))
            .tooltip(crate::settings::widgets::text_tooltip("Reload"))
            .when(path.is_none(), |el| el.opacity(0.4).cursor_default())
            .on_click(cx.listener(move |_, _, _, cx| {
                reload_target.update(cx, |view, cx| view.reload(cx));
            }))
            .child(
                icon(icons::REFRESH)
                    .size(px(crate::surface_chrome::ICON_SIZE))
                    .text_color(muted),
            );
        let tweaks = view
            .read(cx)
            .design_path()
            .is_some()
            .then(|| self.render_tweaks_toggle(key, cx))
            .flatten();
        let has_design = view.read(cx).design_path().is_some();
        let overflow = self.render_design_overflow(key, has_design, cx);
        let surface = self.render_design_mode_toggle(key, false, cx);
        crate::surface_chrome::toolbar(&theme)
            .child(surface)
            .child(trigger)
            .child(viewports)
            .child(modes)
            .children(tweaks)
            // The simpler interface reloads from the ⋯ menu.
            .when(!simple, |el| el.child(reload))
            .child(overflow)
    }

    /// The page followed a link to a file that isn't a design (an image, a
    /// text file): say so, and offer the way back. Edits, tweaks, comments
    /// and exports are off until then.
    fn render_off_design_hint(
        &mut self,
        key: &str,
        design: &str,
        shown: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let owner = key.to_string();
        let back = design.to_string();
        div()
            .id("design-off-design")
            .w_full()
            .flex_none()
            .px(px(crate::surface_chrome::EDGE_INSET + 2.0))
            .py(px(5.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_b_1()
            .border_color(theme.border)
            .bg(if theme.is_glass() {
                theme.surface.opacity(0.26)
            } else {
                theme.surface
            })
            .child(
                icon(icons::INFO_CIRCLE)
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(11.5))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(format!(
                        "{} isn’t a design: editing, tweaks and comments are off here.",
                        edit::file_name(shown)
                    ))),
            )
            .child(
                div()
                    .id("design-off-design-back")
                    .flex_none()
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text)
                    .hover(|s| s.bg(crate::theme::wash(0.10)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_design(&owner, Some(&back), None, cx);
                    }))
                    .child(SharedString::from(format!(
                        "Back to {}",
                        model::design_label(design)
                    ))),
            )
            .into_any_element()
    }

    /// Another design opened: its tweaks aren't this one's.
    fn forget_stale_tweaks(&mut self, chat_id: &str, open: Option<&str>) {
        if let Some(chat) = self.design.chats.get_mut(chat_id)
            && chat.tweaks.path() != open
        {
            chat.tweaks.forget();
        }
    }
}

fn design_note(theme: &Theme, title: Option<&str>, body: &str, hint: Option<&str>) -> AnyElement {
    let muted = theme.text_muted;
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            div()
                .max_w(px(300.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .text_center()
                .children(title.map(|title| {
                    div()
                        .text_size(crate::typography::ui_rems(13.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(SharedString::from(title.to_string()))
                }))
                .child(
                    div()
                        .text_size(crate::typography::ui_rems(12.0))
                        .line_height(crate::typography::ui_rems(17.0))
                        .text_color(muted)
                        .child(SharedString::from(body.to_string())),
                )
                .children(hint.map(|hint| {
                    div()
                        .mt(px(4.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(crate::theme::ink(0.04))
                        .text_size(crate::typography::ui_rems(11.5))
                        .text_color(muted)
                        .child(SharedString::from(hint.to_string()))
                })),
        )
        .into_any_element()
}

fn menu_note(theme: &Theme, text: &str) -> gpui::Div {
    div()
        .px(px(8.0))
        .py(px(6.0))
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_muted)
        .child(SharedString::from(text.to_string()))
}

/// Every `designs/**/*.html` in the chat's checkout, by walking `designs/`.
async fn list_design_files(
    client: &crate::files::client::WorkspaceFilesClient,
) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut queue = std::collections::VecDeque::from([(model::DESIGNS_DIR.to_string(), 0usize)]);
    let mut seen = 0usize;
    while let Some((directory, depth)) = queue.pop_front() {
        let mut cursor = None;
        loop {
            let request = halterio_proto::ListWorkspaceDirectoryRequest {
                target: client.target().clone(),
                directory: directory.clone(),
                include_ignored: true,
                cursor: cursor.clone(),
            };
            let page = match client.list_directory(request).await {
                Ok(page) => page,
                Err(error) if directory == model::DESIGNS_DIR => {
                    let text = error.to_string();
                    let lower = text.to_ascii_lowercase();
                    // No designs/ folder is the empty state, not an error.
                    if [
                        "not found",
                        "no such file",
                        "does not exist",
                        "not a directory",
                        "os error 2",
                    ]
                    .iter()
                    .any(|needle| lower.contains(needle))
                    {
                        return Ok(Vec::new());
                    }
                    return Err(text);
                }
                Err(error) => {
                    tracing::debug!(%error, %directory, "design listing skipped a folder");
                    break;
                }
            };
            for entry in page.entries {
                seen += 1;
                match entry.kind {
                    halterio_proto::WorkspaceEntryKind::Directory
                        if depth < MAX_LIST_DEPTH
                            && !entry.name.starts_with('.')
                            && entry.name != "node_modules" =>
                    {
                        queue.push_back((entry.path, depth + 1));
                    }
                    halterio_proto::WorkspaceEntryKind::File => found.push(entry.path),
                    _ => {}
                }
            }
            if seen >= MAX_LISTED_ENTRIES {
                return Ok(model::filter_designs(found.iter().map(String::as_str)));
            }
            match page.next_cursor {
                Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
                _ => break,
            }
        }
    }
    Ok(model::filter_designs(found.iter().map(String::as_str)))
}

#[cfg(feature = "design-fixture")]
fn local_files(directory: &std::path::Path, root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(local_files(&path, root));
        } else if let Ok(relative) = path.strip_prefix(root) {
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    out
}

/// The paths whose modification time changed, appeared or went.
#[cfg(feature = "design-fixture")]
fn changed_paths(
    before: &[(String, Option<std::time::SystemTime>)],
    after: &[(String, Option<std::time::SystemTime>)],
) -> Vec<String> {
    let old: std::collections::HashMap<_, _> = before.iter().cloned().collect();
    let new: std::collections::HashMap<_, _> = after.iter().cloned().collect();
    let mut changed: Vec<String> = new
        .iter()
        .filter(|(path, modified)| old.get(*path) != Some(*modified))
        .map(|(path, _)| path.clone())
        .chain(old.keys().filter(|path| !new.contains_key(*path)).cloned())
        .collect();
    changed.sort();
    changed
}

#[cfg(feature = "design-fixture")]
fn local_signature(root: &std::path::Path) -> Vec<(String, Option<std::time::SystemTime>)> {
    let mut files: Vec<_> = local_files(&root.join(model::DESIGNS_DIR), root)
        .into_iter()
        .map(|path| {
            let modified = std::fs::metadata(root.join(&path))
                .and_then(|m| m.modified())
                .ok();
            (path, modified)
        })
        .collect();
    files.sort();
    files
}

#[cfg(feature = "design-fixture")]
impl Shell {
    /// Serve designs from `root` (a stand-in checkout) instead of the engine,
    /// and open the Design surface on `path`.
    pub fn fixture_open_design(
        &mut self,
        root: PathBuf,
        path: Option<&str>,
        viewport: Option<Viewport>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DesignView>> {
        self.design.fixture_root = Some(root);
        if f32::from(window.viewport_size().width) < 1200.0 {
            self.settings.sidebar_collapsed = true;
        }
        let chat = self.active_chat.clone();
        self.open_design(&chat, path, viewport, cx);
        self.design_view(&chat).cloned()
    }

    pub fn fixture_design_mode(&mut self, mode: DesignMode, cx: &mut Context<Self>) {
        if let Some(view) = self.design_view(&self.active_chat.clone()).cloned() {
            view.update(cx, |view, cx| view.set_mode(mode, cx));
        }
    }

    /// Pick `selector`'s element in the active chat's design (comment mode).
    pub fn fixture_design_pick(&mut self, selector: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.design_view(&self.active_chat.clone()) {
            view.read(cx).fixture_pick(selector);
        }
    }

    /// Type into the open comment box; `submit` then presses Enter.
    pub fn fixture_design_comment(&mut self, text: &str, submit: bool, cx: &mut Context<Self>) {
        let key = self.active_chat.clone();
        let Some(input) = self
            .design
            .chats
            .get(&key)
            .and_then(|chat| chat.comment.as_ref())
            .map(|comment| comment.input.clone())
        else {
            eprintln!("no comment box is open");
            return;
        };
        input.update(cx, |input, cx| input.set_text(text, cx));
        if submit {
            self.commit_design_comment(&key, cx);
        }
        cx.notify();
    }

    pub fn fixture_design_comment_open(&self) -> bool {
        self.design
            .chats
            .get(&self.active_chat)
            .is_some_and(|chat| chat.comment.is_some())
    }

    /// Go to another chat, as its sidebar row does.
    pub fn fixture_open_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.open_chat(chat_id.to_string(), cx);
    }

    /// The design `chat_id`'s surface shows, if it's on screen.
    pub fn fixture_design_on_screen(&self, chat_id: &str, cx: &App) -> Option<String> {
        let view = self.design_view(chat_id)?.read(cx);
        view.presented()
            .then(|| view.path().unwrap_or_default().to_string())
    }

    pub fn fixture_open_design_picker(&mut self, cx: &mut Context<Self>) {
        self.design.picker.open(self.active_chat.clone());
        cx.notify();
    }

    pub fn fixture_close_design_picker(&mut self, cx: &mut Context<Self>) {
        self.close_design_picker(cx);
    }
}
