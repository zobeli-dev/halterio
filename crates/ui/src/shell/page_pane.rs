//! The live page (docs/design/inline-html.md §4.5): a click on a page's
//! picture opens it in the chat's side pane, sandboxed like the picture and
//! hosted the way the Design surface hosts a design.
//!
//! At most one live page per window. Opening another replaces it and leaving
//! the chat closes it, because a page's in-memory state isn't worth a process
//! and it reopens in 100 ms. Closing kills the web process: a page that spins
//! outlives its view otherwise (§4.3).
//!
//! A hidden page gets a grace period and then loses its process, so one that
//! spins doesn't burn a core for as long as its tab stays open behind another.
//! Showing it again loads it again.
//!
//! The strip above the page is GPUI's, so a page can't draw over it or pass
//! as the app. A link never opens by itself: the view hands it to
//! [`Shell::on_page_event`], and it waits there for a confirmation that shows
//! the whole URL (§5). The page knows where that strip will appear, and its
//! URL's length sets the strip's height, so it can draw a button where Open
//! will be. So the first link stays until it's answered, and Open takes a
//! press only 500 ms after the last press anywhere near it, from a pointer
//! that has left where it was when the strip appeared, and never the click
//! that activates the window. That stops clicks landing on Open by accident
//! or by rhythm. It doesn't prove intent: a reader who moves the pointer there
//! and clicks has answered, whatever a page told them to do, so a page also
//! gets only a few answers (`LINK_MAX_CANCELLED`, `LINK_MAX_ANSWERED`).

use super::*;
use crate::design::{BridgeMessage, DesignEvent, DesignView};
use crate::html_frame::{PageRef, ReadError, page_text, page_theme, pages_available};
use crate::html_page::PageTheme;
use crate::tool_images::Loader;
use std::sync::Arc;
use std::time::Instant;

/// A URL longer than this scrolls in the strip rather than pushing the page
/// out of the pane.
const LINK_MAX_HEIGHT: f32 = 120.0;
/// Past this a link isn't offered at all: the reader has to be able to read
/// all of what they confirm. The view drops such a link before copying it
/// (`DesignEvent::LinkTooLong`). It's checked here as well because the URL that
/// does arrive has been parsed and written out again, which can lengthen it.
const LINK_MAX_BYTES: usize = crate::design::model::PAGE_MAX_URL;
/// How long Open stays dead from the strip's first draw, and again from each
/// press while it's dead, so steady clicking never reaches it.
const LINK_ARM_DELAY: Duration = Duration::from_millis(500);
/// How far the pointer has to get from where it was at the first draw. A
/// cursor parked where Open came up has to leave and come back.
const LINK_POINTER_TRAVEL: f32 = 24.0;
/// How often the pointer is looked at until it has left. It's polled because
/// GPUI hears nothing while it's over the page's native view.
const LINK_POINTER_WATCH: Duration = Duration::from_millis(50);
/// Links a page may have turned down before it stops being asked. Each needs
/// a fresh click, so this isn't a loop to break: it's a page offering harmless
/// links until the reader answers by habit, then the one with secrets in it.
const LINK_MAX_CANCELLED: u32 = 3;
/// Answers of either kind, because confirming by habit is the actual danger.
/// Higher, because a report can honestly hold several links worth following.
const LINK_MAX_ANSWERED: u32 = 6;
#[cfg(feature = "ui-fixture")]
thread_local! {
    /// Where Open was last drawn, for the fixture's real clicks.
    static FIXTURE_OPEN: std::cell::Cell<Option<gpui::Bounds<Pixels>>> =
        const { std::cell::Cell::new(None) };
}

/// How long a page out of sight keeps its process.
const HIDDEN_GRACE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct PagePane {
    seq: u64,
    live: Option<LivePage>,
    /// Opening the page took the panel full size, so closing it hands the
    /// panel back. A panel the person expanded stays as they left it.
    expanded_panel: bool,
    /// Where the pointer is, in place of asking the platform: `Some(None)`
    /// is a pointer that can't be known.
    #[cfg(any(test, feature = "ui-fixture"))]
    fake_pointer: Option<Option<Point<Pixels>>>,
}

struct LivePage {
    id: u64,
    /// The panel it's a tab of.
    key: String,
    page: PageRef,
    title: SharedString,
    body: PageBody,
    /// What the strip is asking about a link.
    link: Option<PageLink>,
    /// Links turned down, and links answered either way. They last as long
    /// as this page does, through reloads, so only reopening it resets them.
    links_cancelled: u32,
    links_answered: u32,
    /// Counts down while the page is out of sight.
    sleep: Option<Task<()>>,
    /// Links the fixture would have opened: a real one starts a browser.
    #[cfg(feature = "ui-fixture")]
    fixture_opened: Vec<String>,
}

enum PageBody {
    Reading(#[allow(dead_code)] Task<()>),
    Live(Box<LiveView>),
    Failed(SharedString),
    /// Hidden past the grace, its process gone. Showing it loads it again.
    Asleep,
}

enum PageLink {
    Waiting(WaitingLink),
    /// It was over [`LINK_MAX_BYTES`], so it isn't kept.
    TooLong,
    /// The page has had its answers: it gets no more until it's reopened.
    Stopped,
}

/// A link waiting for the reader.
struct WaitingLink {
    url: SharedString,
    heading: SharedString,
    /// When the delay ends: `None` until the strip is first drawn, because
    /// from the link's arrival a busy frame would eat it.
    armed_at: Option<Instant>,
    /// Where the pointer was at the first draw, or the first place it was
    /// seen after, if that couldn't be known.
    parked: Option<Point<Pixels>>,
    /// The pointer has been [`LINK_POINTER_TRAVEL`] from `parked`.
    left: bool,
    /// The press on Open now under way was one Open takes.
    pressed: bool,
    url_scroll: gpui::ScrollHandle,
    _arm: Option<Task<()>>,
    _watch: Option<Task<()>>,
}

impl WaitingLink {
    /// Whether Open takes a press now, and is drawn as if it does.
    fn alive(&self, now: Instant) -> bool {
        self.left && self.armed_at.is_some_and(|at| now >= at)
    }

    fn pointer_at(&mut self, at: Point<Pixels>) {
        let Some(parked) = self.parked else {
            // Safe when unknown: wherever it's first seen is where it's
            // parked, so a press there has moved nowhere yet.
            self.parked = Some(at);
            return;
        };
        let (x, y) = (f32::from(at.x - parked.x), f32::from(at.y - parked.y));
        self.left |= x.hypot(y) >= LINK_POINTER_TRAVEL;
    }
}

impl LivePage {
    fn links_used_up(&self) -> bool {
        self.links_cancelled >= LINK_MAX_CANCELLED || self.links_answered >= LINK_MAX_ANSWERED
    }

    /// Nothing waiting any more, unless the page is out of answers, which
    /// stays on show until it's reopened.
    fn clear_link(&mut self) {
        self.link = self.links_used_up().then_some(PageLink::Stopped);
    }
}

/// The real pointer, in window points, inside the window or not. GPUI's
/// `mouse_position` is its own copy, updated by events it receives, so it can
/// be stale exactly when this is asked: a click on a link goes to the page's
/// native view.
#[cfg(all(target_os = "macos", not(test)))]
fn platform_pointer(window: &Window) -> Option<Point<Pixels>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let at = view.window()?.mouseLocationOutsideOfEventStream();
    Some(gpui::point(
        px(at.x as f32),
        window.viewport_size().height - px(at.y as f32),
    ))
}

#[cfg(not(all(target_os = "macos", not(test))))]
fn platform_pointer(_: &Window) -> Option<Point<Pixels>> {
    None
}

struct LiveView {
    view: Entity<DesignView>,
    /// What the page was given when its view was made, which is what a
    /// reload brings back.
    built: PageTheme,
    /// What it shows now.
    theme: PageTheme,
    html: Arc<str>,
    _events: Subscription,
}

/// The variables in a theme's `:root{…}`, for `set_var`.
fn theme_vars(css: &str) -> impl Iterator<Item = (&str, &str)> {
    css.strip_prefix(":root{")
        .and_then(|rest| rest.split('}').next())
        .unwrap_or_default()
        .split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .filter(|(name, _)| name.starts_with("--"))
}

/// What the confirmation says above the URL: the host alone, because a long
/// URL wraps wherever it must and its host is what the reader weighs.
fn link_heading(url: &str) -> String {
    match url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
    {
        Some(host) => format!("This page wants to open a link to {host} in your browser:"),
        None => "This page wants to open a link in your browser:".into(),
    }
}

fn apply_theme(view: &Entity<DesignView>, theme: &PageTheme, cx: &App) {
    let view = view.read(cx);
    for (name, value) in theme_vars(&theme.css) {
        view.set_var(name, value);
    }
}

fn read_failure(error: ReadError) -> SharedString {
    match error {
        ReadError::Refused(refused) => refused.note().into(),
        ReadError::Unreachable | ReadError::Stalled => {
            "The device that holds this page can’t be reached.".into()
        }
    }
}

impl Shell {
    /// Show `page` live in the focused session's pane, replacing any live
    /// page. A picture is only ever under a chat, but nothing else checks.
    pub(super) fn open_page(&mut self, page: PageRef, title: SharedString, cx: &mut Context<Self>) {
        if !self.chat_pull_requests_available() || !pages_available() {
            return;
        }
        let key = self.panel_key(cx);
        if let Some(live) = &self.page_pane.live
            && live.key == key
            && live.page == page
        {
            let surface = RightSurface::Page(live.id);
            self.set_surfaces_open(true, cx);
            self.set_right_active(surface, cx);
            self.expand_panel_for_page(cx);
            return;
        }
        self.page_pane.seq += 1;
        let id = self.page_pane.seq;
        let surface = RightSurface::Page(id);
        match self
            .page_pane
            .live
            .as_ref()
            .map(|live| (live.id, live.key.clone()))
        {
            // The new page takes the old one's place in the strip.
            Some((old, old_key)) if old_key == key => {
                self.stop_live_page(cx);
                let old = RightSurface::Page(old);
                self.panels.forget_right_surface(&key, old);
                let tabs = self.right_tabs.entry(key.clone()).or_default();
                match tabs.iter().position(|tab| *tab == old) {
                    Some(index) => tabs[index] = surface,
                    None => tabs.push(surface),
                }
            }
            _ => {
                self.close_live_page(cx);
                self.right_tabs
                    .entry(key.clone())
                    .or_default()
                    .push(surface);
            }
        }
        self.page_pane.live = Some(LivePage {
            id,
            key,
            page,
            title,
            body: PageBody::Failed(SharedString::default()),
            link: None,
            links_cancelled: 0,
            links_answered: 0,
            sleep: None,
            #[cfg(feature = "ui-fixture")]
            fixture_opened: Vec::new(),
        });
        self.read_live_page(cx);
        self.set_surfaces_open(true, cx);
        self.set_right_active(surface, cx);
        self.expand_panel_for_page(cx);
        cx.notify();
    }

    /// A page opens at full size. The conversation is only covered, not
    /// resized, so its picture of the page stays as it was.
    fn expand_panel_for_page(&mut self, cx: &mut Context<Self>) {
        if !self.right_pane_expanded {
            self.toggle_right_pane_expand(cx);
            self.page_pane.expanded_panel = self.right_pane_expanded;
        }
    }

    /// The page opened in `key` is gone: back to the conversation, if opening
    /// it is what took the panel full size. On a chat switch `key` is the chat
    /// being left, whose saved state is all there is to change.
    fn collapse_panel_after_page(&mut self, key: &str, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.page_pane.expanded_panel) {
            return;
        }
        self.panels.update(key, |panels| panels.right_expanded = false);
        if self.right_pane_expanded && self.panel_key(cx) == key {
            self.toggle_right_pane_expand(cx);
        }
    }

    /// Fetch the live page's text and give it a view.
    fn read_live_page(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.page_pane.live.as_ref().map(|live| live.page.clone()) else {
            return;
        };
        let loader = {
            let state = self.state.read(cx);
            Loader {
                engine: state.engine().cloned(),
                local_device: state.local_device_id.clone(),
            }
        };
        let id = self.page_pane.live.as_ref().map(|live| live.id);
        let text = page_text(page, loader, cx);
        let task = cx.spawn(async move |this, cx| {
            let text = text.await;
            this.update(cx, |this, cx| {
                // Replaced or closed while it read.
                if this.page_pane.live.as_ref().map(|live| live.id) != id {
                    return;
                }
                match text {
                    Ok(html) => this.show_live_page(html, cx),
                    Err(error) => {
                        if let Some(live) = &mut this.page_pane.live {
                            live.body = PageBody::Failed(read_failure(error));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(live) = &mut self.page_pane.live {
            live.body = PageBody::Reading(task);
        }
    }

    fn show_live_page(&mut self, html: Arc<str>, cx: &mut Context<Self>) {
        let theme = page_theme(cx);
        let view = cx.new(|cx| DesignView::for_page(html.clone(), &theme, cx));
        let events = cx.subscribe(&view, Self::on_page_event);
        if let Some(live) = &mut self.page_pane.live {
            live.body = PageBody::Live(Box::new(LiveView {
                view,
                built: theme.clone(),
                theme,
                html,
                _events: events,
            }));
        }
    }

    fn live_view(&self, view: &Entity<DesignView>) -> Option<&LiveView> {
        match &self.page_pane.live.as_ref()?.body {
            PageBody::Live(live) if live.view == *view => Some(live),
            _ => None,
        }
    }

    fn on_page_event(
        &mut self,
        view: Entity<DesignView>,
        event: &DesignEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live_view(&view) else {
            return;
        };
        match event {
            DesignEvent::OpenLink(url) => self.offer_page_link(url, cx),
            DesignEvent::LinkTooLong => self.refuse_page_link(cx),
            // A load brings back the theme the view was made with.
            DesignEvent::Message(BridgeMessage::Loaded(_)) if live.theme != live.built => {
                apply_theme(&view, &live.theme, cx);
            }
            // A press in the page while Open is dead counts like one on it.
            DesignEvent::Message(BridgeMessage::Gesture) => {
                let now = cx.background_executor().now();
                if let Some(link) = self.waiting_link()
                    && link.armed_at.is_some()
                    && !link.alive(now)
                {
                    self.restart_link_delay(cx);
                }
            }
            DesignEvent::Changed => cx.notify(),
            _ => {}
        }
    }

    fn waiting_link(&mut self) -> Option<&mut WaitingLink> {
        match &mut self.page_pane.live.as_mut()?.link {
            Some(PageLink::Waiting(link)) => Some(link),
            _ => None,
        }
    }

    fn page_pointer(&self, window: &Window) -> Option<Point<Pixels>> {
        #[cfg(any(test, feature = "ui-fixture"))]
        if let Some(pointer) = self.page_pane.fake_pointer {
            return pointer;
        }
        platform_pointer(window)
    }

    /// The page wants a link opened. Whatever the strip is showing stays until
    /// it's answered: a page that could replace it could swap a URL on its
    /// way to being confirmed, or a notice for a link under a moving hand.
    fn offer_page_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(live) = &mut self.page_pane.live else {
            return;
        };
        if live.link.is_some() {
            return;
        }
        live.link = Some(if url.len() > LINK_MAX_BYTES {
            PageLink::TooLong
        } else {
            PageLink::Waiting(WaitingLink {
                url: url.to_owned().into(),
                heading: link_heading(url).into(),
                armed_at: None,
                parked: None,
                left: false,
                pressed: false,
                url_scroll: Default::default(),
                _arm: None,
                _watch: None,
            })
        });
        cx.notify();
    }

    /// The strip is being drawn: the delay starts now, from where the pointer
    /// is now.
    fn arm_page_link(&mut self, window: &Window, cx: &mut Context<Self>) {
        let pointer = self.page_pointer(window);
        let Some(link) = self.waiting_link() else {
            return;
        };
        if link.armed_at.is_some() {
            return;
        }
        link.parked = pointer;
        let watch = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(LINK_POINTER_WATCH).await;
                let watching =
                    this.update_in(cx, |this, window, cx| this.watch_page_pointer(window, cx));
                if !matches!(watching, Ok(true)) {
                    return;
                }
            }
        });
        if let Some(link) = self.waiting_link() {
            link._watch = Some(watch);
        }
        self.restart_link_delay(cx);
        // The URL's overflow is known once it's laid out, for the scroll cue.
        window.request_animation_frame();
    }

    /// Whether to keep watching.
    fn watch_page_pointer(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let pointer = self.page_pointer(window);
        let Some(link) = self.waiting_link() else {
            return false;
        };
        if let Some(pointer) = pointer {
            link.pointer_at(pointer);
        }
        if link.left {
            cx.notify();
        }
        !link.left
    }

    /// A link too long to show: the reader clicked something and is told why
    /// nothing happened. Like any link, it waits behind what's in the strip.
    fn refuse_page_link(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = &mut self.page_pane.live
            && live.link.is_none()
        {
            live.link = Some(PageLink::TooLong);
            cx.notify();
        }
    }

    /// Open is dead for the whole delay from now, and redrawn when it ends.
    fn restart_link_delay(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let redraw = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LINK_ARM_DELAY).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        });
        if let Some(link) = self.waiting_link() {
            link.armed_at = Some(now + LINK_ARM_DELAY);
            link.pressed = false;
            link._arm = Some(redraw);
        }
        cx.notify();
    }

    /// The window came forward. Anything armed behind it may not have been
    /// seen, and the pointer was somewhere else.
    pub(super) fn page_window_activated(&mut self, cx: &mut Context<Self>) {
        if self
            .waiting_link()
            .is_some_and(|link| link.armed_at.is_some())
        {
            self.restart_link_delay(cx);
        }
    }

    /// A press in the strip. Only one on Open can count, and only if Open is
    /// alive and this isn't the click that activates the window, which on
    /// macOS reaches it (`acceptsFirstMouse`). Any other press while Open is
    /// dead restarts the delay, so a rhythm can't get past it.
    fn press_page_link(&mut self, event: &MouseDownEvent, on_open: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(link) = self.waiting_link() else {
            return;
        };
        link.pointer_at(event.position);
        let takes = !event.first_mouse && link.alive(now);
        link.pressed = on_open && takes;
        if !takes {
            self.restart_link_delay(cx);
        }
    }

    /// The reader answered about `url`, the one on the button they used.
    fn answer_page_link(&mut self, url: &SharedString, open: bool, cx: &mut Context<Self>) {
        let Some(live) = &mut self.page_pane.live else {
            return;
        };
        let Some(PageLink::Waiting(link)) = &live.link else {
            return;
        };
        if link.url != *url || (open && !link.pressed) {
            return;
        }
        live.links_answered += 1;
        live.links_cancelled += u32::from(!open);
        live.clear_link();
        if open {
            #[cfg(feature = "ui-fixture")]
            live.fixture_opened.push(url.to_string());
            // GPUI tests record the URL in memory, even with demo features enabled.
            #[cfg(any(test, not(feature = "ui-fixture")))]
            cx.open_url(url);
        }
        cx.notify();
    }

    /// The too-long notice went away. It's still a link turned down.
    fn dismiss_page_link(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = &mut self.page_pane.live
            && matches!(live.link, Some(PageLink::TooLong))
        {
            live.links_answered += 1;
            live.links_cancelled += 1;
            live.clear_link();
        }
        cx.notify();
    }

    /// End the live page's process and forget it, leaving its tab to the
    /// caller.
    fn stop_live_page(&mut self, cx: &mut Context<Self>) -> Option<LivePage> {
        let live = self.page_pane.live.take()?;
        if let PageBody::Live(page) = &live.body {
            page.view.update(cx, |view, _| view.kill());
        }
        Some(live)
    }

    /// The tab was closed, through `close_right_surface`.
    pub(super) fn drop_live_page(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = self.stop_live_page(cx) {
            self.collapse_panel_after_page(&live.key, cx);
        }
    }

    /// Close the live page and its tab, wherever it is: the chat it belongs
    /// to is being left.
    pub(super) fn close_live_page(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.stop_live_page(cx) else {
            return;
        };
        self.collapse_panel_after_page(&live.key, cx);
        let surface = RightSurface::Page(live.id);
        if let Some(tabs) = self.right_tabs.get_mut(&live.key) {
            tabs.retain(|tab| *tab != surface);
        }
        self.panels.forget_right_surface(&live.key, surface);
        let fallback = self.panels.right_surface_fallback(
            &live.key,
            self.right_tabs
                .get(&live.key)
                .into_iter()
                .flatten()
                .copied(),
        );
        self.panels.update(&live.key, |panels| {
            if panels.right_active == surface {
                panels.right_active = fallback;
            }
        });
        self.close_empty_right_pane(&live.key, cx);
    }

    /// The strip's Reload: the page can't reload itself, so this is the only
    /// way, and it goes through `DesignView::reload`, which `load_allowed`
    /// lets past.
    fn reload_live_page(&mut self, cx: &mut Context<Self>) {
        let Some(live) = &mut self.page_pane.live else {
            return;
        };
        live.clear_link();
        match &live.body {
            PageBody::Live(page) => page.view.clone().update(cx, |view, cx| view.reload(cx)),
            PageBody::Failed(_) | PageBody::Asleep => self.read_live_page(cx),
            PageBody::Reading(_) => {}
        }
        cx.notify();
    }

    /// Out of sight past the grace: end the process and let go of the view.
    fn sleep_live_page(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(live) = self.page_pane.live.as_mut().filter(|live| live.id == id) else {
            return;
        };
        if let PageBody::Live(page) = &live.body {
            page.view.update(cx, |view, _| view.kill());
        }
        live.body = PageBody::Asleep;
        live.clear_link();
        live.sleep = None;
        cx.notify();
    }

    pub(super) fn page_tab(&self, id: u64) -> Option<SharedString> {
        self.page_pane
            .live
            .as_ref()
            .filter(|live| live.id == id)
            .map(|live| live.title.clone())
    }

    pub(super) fn page_loading(&self, id: u64, cx: &App) -> bool {
        self.page_pane
            .live
            .as_ref()
            .filter(|live| live.id == id)
            .is_some_and(|live| match &live.body {
                PageBody::Reading(_) => true,
                PageBody::Live(page) => page.view.read(cx).loading(),
                PageBody::Failed(_) | PageBody::Asleep => false,
            })
    }

    /// Keep the page's theme and presentation current. Returns whether a
    /// page is on screen.
    pub(super) fn sync_page_presentation(
        &mut self,
        active: bool,
        dragging: bool,
        resize_inset: Pixels,
        occlusion: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_page_theme(cx);
        let selected = self.resolved_right_active(cx);
        let Some(live) = &mut self.page_pane.live else {
            return false;
        };
        let id = live.id;
        let on_screen = active && selected == RightSurface::Page(id);
        if on_screen {
            live.sleep = None;
        }
        let view = match &live.body {
            PageBody::Live(page) => page.view.clone(),
            PageBody::Asleep if on_screen => {
                self.read_live_page(cx);
                return false;
            }
            _ => return false,
        };
        if !on_screen && live.sleep.is_none() {
            live.sleep = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HIDDEN_GRACE).await;
                this.update(cx, |this, cx| this.sleep_live_page(id, cx))
                    .ok();
            }));
        }
        let presentation = crate::browser::model::presentation(on_screen, dragging);
        view.update(cx, |view, cx| {
            view.set_resize_inset(resize_inset, cx);
            view.set_right_occlusion(occlusion, cx);
            view.set_presentation(presentation, cx);
        });
        on_screen
    }

    /// Follow the app's theme: the variables change in place. A flip between
    /// light and dark needs a new view, because `prefers-color-scheme` and
    /// `color-scheme` are fixed when one is made.
    fn sync_page_theme(&mut self, cx: &mut Context<Self>) {
        let theme = page_theme(cx);
        let Some(LivePage {
            body: PageBody::Live(page),
            ..
        }) = &mut self.page_pane.live
        else {
            return;
        };
        if page.theme.key == theme.key {
            return;
        }
        if page.theme.dark == theme.dark {
            page.theme = theme;
            apply_theme(&page.view, &page.theme, cx);
            return;
        }
        let html = page.html.clone();
        page.view.update(cx, |view, _| view.kill());
        if let Some(live) = &mut self.page_pane.live {
            live.clear_link();
        }
        self.show_live_page(html, cx);
    }

    pub(super) fn render_page_surface(
        &mut self,
        id: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.arm_page_link(window, cx);
        let theme = Theme::of(cx).clone();
        let now = cx.background_executor().now();
        let live = self.page_pane.live.as_ref().filter(|live| live.id == id)?;
        let muted = theme.text_muted;
        let control = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .size(px(crate::surface_chrome::CONTROL_SIZE))
                .flex_none()
                .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(label)
                .hover(|s| s.bg(crate::theme::wash(0.10)))
                .tooltip(crate::settings::widgets::text_tooltip(label))
                .child(
                    icon(glyph)
                        .size(px(crate::surface_chrome::ICON_SIZE))
                        .text_color(muted),
                )
        };
        let strip = crate::surface_chrome::toolbar(&theme)
            .debug_selector(|| "page-strip".into())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::ui_rems(12.0))
                    .text_color(muted)
                    .child("Agent page · no network"),
            )
            .child(
                control("page-reload", icons::REFRESH, "Reload")
                    .on_click(cx.listener(|this, _, _, cx| this.reload_live_page(cx))),
            )
            .child(
                control("page-close", icons::CLOSE, "Close").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.close_right_surface(RightSurface::Page(id), window, cx);
                    },
                )),
            );
        let confirm = live.link.as_ref().map(|link| match link {
            PageLink::Waiting(link) => render_link_confirm(link, link.alive(now), &theme, cx),
            PageLink::TooLong => render_link_too_long(&theme, cx),
            PageLink::Stopped => link_strip("page-link-stopped", &theme).child(link_note(
                "This page has asked to open too many links. Close it and open it again to \
                 open more.",
                &theme,
            )),
        });
        let body: AnyElement = match &live.body {
            PageBody::Live(page) => page.view.clone().into_any_element(),
            PageBody::Reading(_) | PageBody::Asleep => {
                page_note(&theme, "Opening the page…").into_any_element()
            }
            PageBody::Failed(reason) => page_note(&theme, reason.clone()).into_any_element(),
        };
        Some(
            div()
                .id("page-surface")
                .size_full()
                .flex()
                .flex_col()
                .child(strip)
                .children(confirm)
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element(),
        )
    }
}

fn page_note(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.0))
        .text_size(crate::typography::ui_rems(12.5))
        .text_color(theme.text_muted)
        .child(text.into())
}

fn link_button(
    id: &'static str,
    label: &'static str,
    strong: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex_none()
        .h(px(crate::surface_chrome::CONTROL_SIZE))
        .px(px(10.0))
        .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
        .flex()
        .items_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(label)
        .text_size(crate::typography::ui_rems(12.0))
        .when(strong, |el| {
            el.bg(theme.accent_strong).text_color(theme.on_accent)
        })
        .when(!strong, |el| {
            el.text_color(theme.text)
                .hover(|s| s.bg(crate::theme::wash(0.10)))
        })
        .child(label)
}

fn link_strip(id: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| id.into())
        .flex_none()
        .w_full()
        .px(px(crate::surface_chrome::EDGE_INSET))
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.surface_card)
}

fn link_note(text: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_muted)
        .child(text.into())
}

/// The whole URL, in the app's own chrome, before anything leaves. A link
/// holds whatever the page put in it, so this is the last look anyone gets.
/// The buttons carry the URL drawn here, so what's answered is what was read.
fn render_link_confirm(
    link: &WaitingLink,
    alive: bool,
    theme: &Theme,
    cx: &mut Context<Shell>,
) -> gpui::Stateful<gpui::Div> {
    let (cancel, open) = (link.url.clone(), link.url.clone());
    let cut_off = link.url_scroll.max_offset().y > px(0.);
    link_strip("page-link-confirm", theme)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event, _, cx| this.press_page_link(event, false, cx)),
        )
        .child(link_note(link.heading.clone(), theme))
        .child(
            div()
                .id("page-link-url")
                .debug_selector(|| "page-link-url".into())
                .max_h(px(LINK_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&link.url_scroll)
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::ui_rems(12.0))
                .text_color(theme.text)
                .child(link.url.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(crate::surface_chrome::CONTROL_GAP))
                .child(div().flex_1().min_w_0().when(cut_off, |cue| {
                    cue.debug_selector(|| "page-link-scroll-cue".into())
                        .child(link_note("Scroll to read all of it.", theme))
                }))
                .child(
                    link_button("page-link-cancel", "Cancel", false, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.answer_page_link(&cancel, false, cx)
                        }),
                    ),
                )
                .child({
                    let button = link_button("page-link-open", "Open link", true, theme)
                        .when(!alive, |el| el.opacity(0.5).cursor_default())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event, _, cx| {
                                cx.stop_propagation();
                                this.press_page_link(event, true, cx);
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.answer_page_link(&open, true, cx)
                        }));
                    #[cfg(feature = "ui-fixture")]
                    let button = button.relative().child(
                        gpui::canvas(
                            |bounds, _, _| FIXTURE_OPEN.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                    button
                }),
        )
}

/// There's no showing all of it, so there's nothing to confirm.
fn render_link_too_long(theme: &Theme, cx: &mut Context<Shell>) -> gpui::Stateful<gpui::Div> {
    link_strip("page-link-too-long", theme)
        .child(link_note(
            "This page tried to open a link too long to show, so it wasn’t opened.",
            theme,
        ))
        .child(
            div().flex().justify_end().child(
                link_button("page-link-dismiss", "Dismiss", false, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_page_link(cx))),
            ),
        )
}

/// What an agent is told when a preview can't be made.
pub(super) fn preview_error(error: crate::html_page::RenderError) -> String {
    use crate::html_page::RenderError;
    match error {
        RenderError::TimedOut => "The page didn’t finish rendering within 8 seconds.".into(),
        RenderError::Crashed => "The page crashed while it rendered.".into(),
        RenderError::Unsupported => crate::html_frame::unsupported_note().into(),
        RenderError::Failed(error) => error,
    }
}

#[cfg(feature = "ui-fixture")]
impl Shell {
    /// What the fixture checks the pane by: the live page's id and title.
    pub fn fixture_live_page(&self) -> Option<(u64, SharedString)> {
        let live = self.page_pane.live.as_ref()?;
        Some((live.id, live.title.clone()))
    }

    pub fn fixture_live_page_view(&self) -> Option<Entity<DesignView>> {
        match &self.page_pane.live.as_ref()?.body {
            PageBody::Live(page) => Some(page.view.clone()),
            _ => None,
        }
    }

    /// The tabs of the focused pane, for counting pages.
    pub fn fixture_page_tabs(&self, cx: &App) -> usize {
        let key = self.panel_key(cx);
        self.right_tabs.get(&key).map_or(0, |tabs| {
            tabs.iter()
                .filter(|tab| matches!(tab, RightSurface::Page(_)))
                .count()
        })
    }

    /// The link waiting in the strip, and whether Open is alive.
    pub fn fixture_page_link_shown(&self, cx: &App) -> Option<(String, bool)> {
        match self.page_pane.live.as_ref()?.link.as_ref()? {
            PageLink::Waiting(link) => {
                let alive = link.alive(cx.background_executor().now());
                Some((link.url.to_string(), alive))
            }
            PageLink::TooLong => Some(("(too long)".into(), false)),
            PageLink::Stopped => Some(("(stopped)".into(), false)),
        }
    }

    /// What the platform really says, whatever the fixture told the pane.
    pub fn fixture_platform_pointer(&self, window: &Window) -> Option<Point<Pixels>> {
        platform_pointer(window)
    }

    /// Where to say the pointer is: a click sent to the window moves nothing.
    pub fn fixture_set_pointer(&mut self, at: Point<Pixels>) {
        self.page_pane.fake_pointer = Some(Some(at));
    }

    pub fn fixture_cancel_page_link(&mut self, cx: &mut Context<Self>) {
        match self.waiting_link().map(|link| link.url.clone()) {
            Some(url) => self.answer_page_link(&url, false, cx),
            None => self.dismiss_page_link(cx),
        }
    }

    /// Where Open was last drawn, in window points.
    pub fn fixture_open_button(&self) -> Option<gpui::Bounds<Pixels>> {
        FIXTURE_OPEN.get()
    }

    /// What the strip's Open would have sent to the browser.
    pub fn fixture_opened_links(&self) -> Vec<String> {
        let live = self.page_pane.live.as_ref();
        live.map(|live| live.fixture_opened.clone())
            .unwrap_or_default()
    }

    pub fn fixture_reload_page(&mut self, cx: &mut Context<Self>) {
        self.reload_live_page(cx);
    }

    pub fn fixture_page_presented(&self, cx: &App) -> bool {
        self.fixture_live_page_view()
            .is_some_and(|view| view.read(cx).presented())
    }

    /// Answer an `html_preview`, as the engine would ask for one.
    pub fn fixture_html_preview(
        &mut self,
        html: &str,
        width: Option<u32>,
        appearance: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Task<Option<serde_json::Value>> {
        let request = serde_json::json!({
            "requestId": "fixture", "chatId": "fixture", "kind": "htmlPreview",
            "html": html, "width": width, "appearance": appearance,
        });
        let Ok(request) = serde_json::from_value(request) else {
            return Task::ready(None);
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(18);
        let capture = self.capture_design(request, deadline, cx);
        cx.background_spawn(async move { serde_json::to_value(capture.await).ok() })
    }

    pub fn fixture_page_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.fixture_live_page_view() {
            self.on_page_event(view, &DesignEvent::OpenLink(url.to_string()), cx);
        }
    }
}

#[cfg(test)]
impl Shell {
    fn fixture_view(&self) -> Entity<DesignView> {
        match &self.page_pane.live.as_ref().expect("a live page").body {
            PageBody::Live(page) => page.view.clone(),
            _ => panic!("the page isn't live"),
        }
    }

    /// As if the pointer were parked here when the strip was first drawn.
    fn park_pointer(&mut self, at: Point<Pixels>) {
        self.page_pane.fake_pointer = Some(Some(at));
        let link = self.waiting_link().expect("a link");
        link.parked = Some(at);
        link.left = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_confirmation_names_the_host() {
        assert_eq!(
            link_heading("https://evil.example/?next=https://bank.example"),
            "This page wants to open a link to evil.example in your browser:"
        );
        assert_eq!(
            link_heading("not a url"),
            "This page wants to open a link in your browser:"
        );
    }

    fn page(name: &str) -> PageRef {
        let id = if name == "a" { "a" } else { "b" }.repeat(8);
        PageRef {
            owner: "dev-a".into(),
            path: format!("/u/h_{id}-0000-4000-8000-000000000000-page.html"),
        }
    }

    /// A shell on a chat, with pages on and two pages' text in hand.
    fn shell_on_chat(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<Shell> {
        crate::html_frame::set_pages_for_test(true);
        let dir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
        cx.update(|cx| {
            halterio_editor::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
            crate::html_frame::remember_page_for_test(page("a"), "<p>a</p>", cx);
            crate::html_frame::remember_page_for_test(page("b"), "<p>b</p>", cx);
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(
                state,
                EngineBootConfig {
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: halterio_proto::HarnessId::Mock,
                },
                cx,
            );
            shell.active_chat = "chat".into();
            shell.page_pane.fake_pointer = Some(None);
            shell
        });
        cx.run_until_parked();
        window
    }

    fn live_id(window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext) -> Option<u64> {
        window
            .read_with(cx, |shell, _| {
                shell.page_pane.live.as_ref().map(|live| live.id)
            })
            .unwrap()
    }

    fn page_tabs(window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext) -> Vec<u64> {
        window
            .read_with(cx, |shell, _| {
                shell
                    .right_tabs
                    .get("chat")
                    .into_iter()
                    .flatten()
                    .filter_map(|tab| match tab {
                        RightSurface::Page(id) => Some(*id),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap()
    }

    fn open(
        window: &gpui::WindowHandle<Shell>,
        name: &str,
        cx: &mut gpui::TestAppContext,
    ) -> Option<u64> {
        window
            .update(cx, |shell, _, cx| {
                shell.open_page(page(name), name.to_string().into(), cx)
            })
            .unwrap();
        cx.run_until_parked();
        live_id(window, cx)
    }

    #[gpui::test]
    fn opening_a_second_page_replaces_the_first_in_its_tab(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        let first = open(&window, "a", cx).expect("a live page");
        assert_eq!(page_tabs(&window, cx), [first]);
        // The same page again is the same view, and no new process.
        assert_eq!(open(&window, "a", cx), Some(first));
        let second = open(&window, "b", cx).expect("a live page");
        assert_ne!(first, second);
        assert_eq!(page_tabs(&window, cx), [second], "one live page per window");
        let active = window
            .read_with(cx, |shell, cx| shell.resolved_right_active(cx))
            .unwrap();
        assert_eq!(active, RightSurface::Page(second));
        crate::html_frame::set_pages_for_test(false);
    }

    fn panel_expanded(
        window: &gpui::WindowHandle<Shell>,
        cx: &mut gpui::TestAppContext,
    ) -> bool {
        window
            .read_with(cx, |shell, _| shell.right_pane_expanded)
            .unwrap()
    }

    fn add_other_tab(window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext) {
        window
            .update(cx, |shell, _, _| {
                shell
                    .right_tabs
                    .entry("chat".to_string())
                    .or_default()
                    .push(RightSurface::Simulators);
            })
            .unwrap();
    }

    fn close_page(id: u64, window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext) {
        window
            .update(cx, |shell, window, cx| {
                shell.close_right_surface(RightSurface::Page(id), window, cx)
            })
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn opening_a_page_takes_the_panel_full_size(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        assert!(!panel_expanded(&window, cx));
        open(&window, "a", cx).expect("a live page");
        assert!(panel_expanded(&window, cx));

        // Collapsed by hand, the same page opens full size again.
        window
            .update(cx, |shell, _, cx| shell.toggle_right_pane_expand(cx))
            .unwrap();
        assert!(!panel_expanded(&window, cx));
        open(&window, "a", cx).expect("a live page");
        assert!(panel_expanded(&window, cx));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn closing_a_page_hands_the_panel_back(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        let id = open(&window, "a", cx).expect("a live page");
        // Another tab keeps the pane open, and it mustn't stay full size.
        add_other_tab(&window, cx);
        close_page(id, &window, cx);
        assert!(!panel_expanded(&window, cx));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_panel_the_person_expanded_stays_expanded(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        window
            .update(cx, |shell, _, cx| {
                shell.set_surfaces_open(true, cx);
                shell.toggle_right_pane_expand(cx);
            })
            .unwrap();
        assert!(panel_expanded(&window, cx));
        let id = open(&window, "a", cx).expect("a live page");
        add_other_tab(&window, cx);
        close_page(id, &window, cx);
        assert!(panel_expanded(&window, cx));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_pending_link_goes_with_a_reload(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                shell.offer_page_link("https://a.example/", cx);
                shell.reload_live_page(cx);
                assert!(shell.page_pane.live.as_ref().unwrap().link.is_none());
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn leaving_the_chat_closes_the_page_and_its_tab(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        let id = open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                shell.active_chat = "other".into();
                shell.close_live_page(cx);
                assert!(shell.page_pane.live.is_none());
                assert!(shell.page_tab(id).is_none());
                assert_ne!(
                    shell.panels.get("chat").right_active,
                    RightSurface::Page(id),
                    "the old chat keeps no dead tab"
                );
            })
            .unwrap();
        assert!(page_tabs(&window, cx).is_empty());
        crate::html_frame::set_pages_for_test(false);
    }

    /// A window drawing the pane's surface alone, through the real strip.
    struct PaneHost {
        shell: Entity<Shell>,
        id: u64,
    }

    impl Render for PaneHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let id = self.id;
            self.shell
                .update(cx, |shell, cx| shell.render_page_surface(id, window, cx))
                .unwrap_or_else(|| gpui::Empty.into_any_element())
        }
    }

    /// The strip on screen with `url` offered, its Open still dead. A body
    /// that isn't a web view: a test's thread can't host one.
    fn strip_with_link<'a>(
        url: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (gpui::WindowHandle<Shell>, &'a mut gpui::VisualTestContext) {
        let window = shell_on_chat(cx);
        let id = open(&window, "a", cx).expect("a live page");
        let shell = window.root(cx).unwrap();
        window
            .update(cx, |shell, _, cx| {
                shell.page_pane.live.as_mut().unwrap().body = PageBody::Failed("".into());
                // Away from the strip: where a reader's pointer is after
                // clicking a link in the page.
                shell.page_pane.fake_pointer = Some(Some(gpui::point(px(1.), px(2000.))));
                shell.offer_page_link(url, cx);
            })
            .unwrap();
        let (_, visual) = cx.add_window_view(move |_, _| PaneHost { shell, id });
        visual.run_until_parked();
        (window, visual)
    }

    fn waiting(
        window: &gpui::WindowHandle<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> Option<String> {
        window
            .read_with(cx, |shell, _| {
                match shell.page_pane.live.as_ref()?.link.as_ref()? {
                    PageLink::Waiting(link) => Some(link.url.to_string()),
                    PageLink::TooLong | PageLink::Stopped => None,
                }
            })
            .unwrap()
    }

    fn open_button(cx: &mut gpui::VisualTestContext) -> gpui::Point<Pixels> {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds("page-link-open")
            .expect("the strip")
            .center()
    }

    const LINK: &str = "https://example.com/?secret=1";

    #[gpui::test]
    fn the_second_press_of_a_double_click_cant_reach_open(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        cx.simulate_click(center, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None);
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK), "still asking");
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_press_begun_before_open_was_alive_doesnt_count(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        let none = gpui::Modifiers::default();
        cx.simulate_mouse_down(center, gpui::MouseButton::Left, none);
        cx.executor().advance_clock(LINK_ARM_DELAY * 2);
        cx.run_until_parked();
        cx.simulate_mouse_up(center, gpui::MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None, "held through the delay");
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn open_works_once_its_alive(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        cx.executor().advance_clock(LINK_ARM_DELAY);
        cx.run_until_parked();
        let center = open_button(cx);
        cx.simulate_click(center, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        assert_eq!(waiting(&window, cx), None, "answered");
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn the_delay_starts_when_the_strip_is_drawn(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| shell.offer_page_link(LINK, cx))
            .unwrap();
        // Nothing has drawn the strip, however long that takes.
        cx.executor().advance_clock(LINK_ARM_DELAY * 4);
        let armed_at = window
            .read_with(cx, |shell, _| {
                match &shell.page_pane.live.as_ref().unwrap().link {
                    Some(PageLink::Waiting(link)) => link.armed_at,
                    _ => panic!("no link"),
                }
            })
            .unwrap();
        assert_eq!(armed_at, None);
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn cancel_needs_no_waiting(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let cancel = cx.debug_bounds("page-link-cancel").expect("the strip");
        cx.simulate_click(cancel.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(waiting(&window, cx), None);
        assert_eq!(cx.opened_url(), None);
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_second_link_cant_replace_the_first(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        window
            .update(cx, |shell, _, cx| {
                shell.offer_page_link("https://b.example/", cx);
                shell.offer_page_link(&"x".repeat(LINK_MAX_BYTES + 1), cx);
            })
            .unwrap();
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        cx.executor().advance_clock(LINK_ARM_DELAY);
        cx.run_until_parked();
        let center = open_button(cx);
        cx.simulate_click(center, gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_button_only_answers_for_the_url_it_drew(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        window
            .update(cx, |shell, _, cx| {
                let live = shell.page_pane.live.as_mut().unwrap();
                let Some(PageLink::Waiting(link)) = &mut live.link else {
                    panic!("no link");
                };
                // Alive, and pressed: only the URL is wrong.
                link.pressed = true;
                shell.answer_page_link(&"https://b.example/".into(), true, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None);
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_link_too_long_to_show_isnt_kept_and_says_so(cx: &mut gpui::TestAppContext) {
        let at_limit = format!("https://a.example/?{}", "x".repeat(LINK_MAX_BYTES - 19));
        assert_eq!(at_limit.len(), LINK_MAX_BYTES);
        let over = format!("{at_limit}x");
        let (window, cx) = strip_with_link(&over, cx);
        let refused = window
            .read_with(cx, |shell, _| {
                matches!(
                    shell.page_pane.live.as_ref().unwrap().link,
                    Some(PageLink::TooLong)
                )
            })
            .unwrap();
        assert!(refused);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("page-link-open").is_none());
        let dismiss = cx.debug_bounds("page-link-dismiss").expect("the notice");
        cx.simulate_click(dismiss.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        window
            .update(cx, |shell, _, cx| shell.offer_page_link(&at_limit, cx))
            .unwrap();
        assert_eq!(waiting(&window, cx).as_deref(), Some(at_limit.as_str()));
        crate::html_frame::set_pages_for_test(false);
    }

    fn present(window: &gpui::WindowHandle<Shell>, shown: bool, cx: &mut gpui::TestAppContext) {
        window
            .update(cx, |shell, _, cx| {
                shell.sync_page_presentation(shown, false, px(0.), px(0.), cx);
            })
            .unwrap();
        cx.run_until_parked();
    }

    fn is_live(window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext) -> bool {
        window
            .read_with(cx, |shell, _| {
                matches!(
                    shell.page_pane.live.as_ref().unwrap().body,
                    PageBody::Live(_)
                )
            })
            .unwrap()
    }

    #[gpui::test]
    fn a_hidden_page_loses_its_process_and_comes_back_when_shown(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        let id = open(&window, "a", cx).expect("a live page");
        present(&window, false, cx);
        cx.executor()
            .advance_clock(HIDDEN_GRACE - Duration::from_secs(1));
        cx.run_until_parked();
        assert!(is_live(&window, cx), "still inside the grace");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert!(!is_live(&window, cx), "out of sight past the grace");
        assert_eq!(live_id(&window, cx), Some(id), "the tab stays");
        present(&window, true, cx);
        assert!(is_live(&window, cx), "showing it loads it again");
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn showing_a_page_inside_the_grace_keeps_it(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        let view = window
            .read_with(cx, |shell, _| shell.fixture_view())
            .unwrap();
        present(&window, false, cx);
        cx.executor().advance_clock(HIDDEN_GRACE / 2);
        cx.run_until_parked();
        // Back in view of the panel: on-screen needs the tab selected too.
        window
            .update(cx, |shell, _, _| {
                let key = "chat";
                let surface = RightSurface::Page(shell.page_pane.live.as_ref().unwrap().id);
                shell
                    .panels
                    .update(key, |panels| panels.right_active = surface);
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                shell.sync_page_presentation(true, false, px(0.), px(0.), cx);
                assert!(
                    shell.page_pane.live.as_ref().unwrap().sleep.is_none(),
                    "the countdown stops"
                );
                assert!(
                    shell.fixture_view() == view,
                    "a glance at another tab costs nothing"
                );
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_hidden_page_drops_its_link(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| shell.offer_page_link(LINK, cx))
            .unwrap();
        present(&window, false, cx);
        cx.executor().advance_clock(HIDDEN_GRACE);
        cx.run_until_parked();
        let link = window
            .read_with(cx, |shell, _| {
                shell.page_pane.live.as_ref().unwrap().link.is_some()
            })
            .unwrap();
        assert!(!link);
        crate::html_frame::set_pages_for_test(false);
    }

    fn park_on_open(
        window: &gpui::WindowHandle<Shell>,
        cx: &mut gpui::VisualTestContext,
    ) -> gpui::Point<Pixels> {
        let center = open_button(cx);
        window
            .update(cx, |shell, _, _| shell.park_pointer(center))
            .unwrap();
        center
    }

    fn wait(cx: &mut gpui::VisualTestContext, ms: u64) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    fn click(at: gpui::Point<Pixels>, cx: &mut gpui::VisualTestContext) {
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn clicks_every_150ms_for_a_second_open_nothing(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = park_on_open(&window, cx);
        for _ in 0..7 {
            click(center, cx);
            wait(cx, 150);
        }
        assert_eq!(cx.opened_url(), None, "steady clicking got through");
        // Nor when the rhythm stops, with the pointer still where it was.
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url(), None);
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn steady_clicking_gets_nowhere_even_after_the_pointer_moved(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        // The pointer started elsewhere, so only the delay stands in the way.
        for _ in 0..14 {
            click(center, cx);
            wait(cx, 150);
        }
        assert_eq!(cx.opened_url(), None, "each press restarts the delay");
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        // One pause is all it takes to answer properly.
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn an_unmoved_click_at_600ms_opens_nothing(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = park_on_open(&window, cx);
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url(), None, "a parked cursor opened it");
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_first_mouse_press_opens_nothing(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        wait(cx, 1000);
        let center = open_button(cx);
        let modifiers = gpui::Modifiers::default();
        cx.simulate_event(MouseDownEvent {
            position: center,
            modifiers,
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: true,
        });
        cx.simulate_mouse_up(center, MouseButton::Left, modifiers);
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None, "the focusing click reached Open");
        assert_eq!(waiting(&window, cx).as_deref(), Some(LINK));
        // It restarted the delay, too: the next press is too soon.
        click(center, cx);
        assert_eq!(cx.opened_url(), None);
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn someone_who_reads_moves_to_open_and_clicks_succeeds_first_time(
        cx: &mut gpui::TestAppContext,
    ) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        // Reading, then the pointer on its way over, as the platform reports it.
        wait(cx, 2000);
        window
            .update(cx, |shell, _, _| {
                shell.page_pane.fake_pointer = Some(Some(center))
            })
            .unwrap();
        wait(cx, 100);
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK), "the first click");
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn the_delay_ending_is_enough_if_the_pointer_was_already_on_its_way(
        cx: &mut gpui::TestAppContext,
    ) {
        // A press the poll hasn't seen yet still counts as having moved.
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        wait(cx, 600);
        assert!(
            !window
                .update(cx, |shell, _, _| shell.waiting_link().unwrap().left)
                .unwrap()
        );
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_parked_pointer_has_to_leave_and_come_back(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = park_on_open(&window, cx);
        wait(cx, 600);
        let at = |x: f32| gpui::point(center.x - px(x), center.y);
        // Too close to count, on the spot, or 20 px away.
        window
            .update(cx, |shell, _, _| {
                shell.page_pane.fake_pointer = Some(Some(at(20.)))
            })
            .unwrap();
        wait(cx, 100);
        click(center, cx);
        assert_eq!(cx.opened_url(), None);
        // Away and back: it's seen leaving, though it ends where it began.
        window
            .update(cx, |shell, _, _| {
                shell.page_pane.fake_pointer = Some(Some(at(30.)))
            })
            .unwrap();
        wait(cx, 100);
        window
            .update(cx, |shell, _, _| {
                shell.page_pane.fake_pointer = Some(Some(center))
            })
            .unwrap();
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn an_unknown_pointer_is_taken_as_parked_where_its_first_seen(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        window
            .update(cx, |shell, _, _| {
                shell.page_pane.fake_pointer = Some(None);
                let link = shell.waiting_link().unwrap();
                link.parked = None;
                link.left = false;
            })
            .unwrap();
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url(), None, "nothing says it ever moved");
        // A press elsewhere shows it did, and Open then works as usual.
        let strip = cx.debug_bounds("page-link-confirm").expect("the strip");
        click(strip.origin + gpui::point(px(20.), px(10.)), cx);
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn the_window_coming_forward_restarts_the_delay(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        let center = open_button(cx);
        wait(cx, 2000);
        window
            .update(cx, |shell, _, cx| shell.page_window_activated(cx))
            .unwrap();
        cx.run_until_parked();
        click(center, cx);
        assert_eq!(cx.opened_url(), None, "armed behind the reader's back");
        wait(cx, 600);
        click(center, cx);
        assert_eq!(cx.opened_url().as_deref(), Some(LINK));
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_press_in_the_page_while_open_is_dead_restarts_the_delay(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        let armed_at = |window: &gpui::WindowHandle<Shell>, cx: &mut gpui::TestAppContext| {
            window
                .update(cx, |shell, _, _| shell.waiting_link().unwrap().armed_at)
                .unwrap()
        };
        window
            .update(cx, |shell, _, cx| {
                shell.offer_page_link(LINK, cx);
                shell.restart_link_delay(cx);
            })
            .unwrap();
        let first = armed_at(&window, cx);
        cx.executor().advance_clock(Duration::from_millis(300));
        // GPUI sees nothing of this press: the page's bridge reports it.
        window
            .update(cx, |shell, _, cx| {
                let view = shell.fixture_view();
                let gesture = DesignEvent::Message(BridgeMessage::Gesture);
                shell.on_page_event(view, &gesture, cx);
            })
            .unwrap();
        assert!(armed_at(&window, cx) > first);
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_link_the_view_dropped_says_so(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                let view = shell.fixture_view();
                shell.on_page_event(view.clone(), &DesignEvent::LinkTooLong, cx);
                assert!(matches!(
                    shell.page_pane.live.as_ref().unwrap().link,
                    Some(PageLink::TooLong)
                ));
                // Dismissing it is one link turned down.
                shell.dismiss_page_link(cx);
                assert!(shell.page_pane.live.as_ref().unwrap().link.is_none());
                assert_eq!(shell.page_pane.live.as_ref().unwrap().links_cancelled, 1);
                // A link waiting stays where it is.
                shell.offer_page_link(LINK, cx);
                shell.on_page_event(view, &DesignEvent::LinkTooLong, cx);
                assert!(shell.waiting_link().is_some());
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_too_long_notice_cant_be_replaced(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                shell.offer_page_link(&"x".repeat(LINK_MAX_BYTES + 1), cx);
                shell.offer_page_link(LINK, cx);
                assert!(matches!(
                    shell.page_pane.live.as_ref().unwrap().link,
                    Some(PageLink::TooLong)
                ));
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    fn answer(shell: &mut Shell, n: usize, open: bool, cx: &mut Context<Shell>) {
        let url = SharedString::from(format!("https://a.example/{n}"));
        shell.offer_page_link(&url, cx);
        if let Some(link) = shell.waiting_link() {
            link.pressed = true;
        }
        shell.answer_page_link(&url, open, cx);
    }

    fn stopped(shell: &Shell) -> bool {
        matches!(
            shell.page_pane.live.as_ref().unwrap().link,
            Some(PageLink::Stopped)
        )
    }

    #[gpui::test]
    fn three_cancels_stop_a_page_offering_links_even_through_a_reload(
        cx: &mut gpui::TestAppContext,
    ) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                answer(shell, 0, false, cx);
                answer(shell, 1, false, cx);
                assert!(!stopped(shell));
                answer(shell, 2, false, cx);
                assert!(stopped(shell));
                shell.offer_page_link("https://secret.example/", cx);
                assert!(stopped(shell), "a fourth link was offered");
                shell.reload_live_page(cx);
                assert!(stopped(shell), "a reload doesn't wipe the slate");
                shell.offer_page_link("https://secret.example/", cx);
                assert!(stopped(shell));
            })
            .unwrap();
        // Only reopening it does.
        window
            .update(cx, |shell, _, cx| shell.close_live_page(cx))
            .unwrap();
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                assert!(!stopped(shell));
                shell.offer_page_link("https://b.example/", cx);
                assert!(shell.waiting_link().is_some());
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn confirming_by_habit_runs_out_too(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        open(&window, "a", cx).expect("a live page");
        window
            .update(cx, |shell, _, cx| {
                for n in 0..LINK_MAX_ANSWERED as usize - 1 {
                    answer(shell, n, true, cx);
                    assert!(!stopped(shell), "a report's links are worth following");
                }
                answer(shell, 99, true, cx);
                assert!(stopped(shell), "and the seventh gets no answer by habit");
            })
            .unwrap();
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_url_past_the_strips_height_says_so(cx: &mut gpui::TestAppContext) {
        let (window, cx) = strip_with_link(LINK, cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("page-link-scroll-cue").is_none());
        let _ = window;
        crate::html_frame::set_pages_for_test(false);
        let mut test = cx.cx.clone();
        let long = format!("https://a.example/?{}", "long ".repeat(1200));
        let (_window, cx) = strip_with_link(&long, &mut test);
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        assert!(cx.debug_bounds("page-link-scroll-cue").is_some());
        crate::html_frame::set_pages_for_test(false);
    }

    #[gpui::test]
    fn a_platform_with_no_pages_opens_nothing(cx: &mut gpui::TestAppContext) {
        let window = shell_on_chat(cx);
        crate::html_frame::set_pages_for_test(false);
        assert_eq!(open(&window, "a", cx), None);
        assert!(page_tabs(&window, cx).is_empty());
    }

    #[test]
    fn a_themes_variables_come_out_of_its_css() {
        let vars: Vec<_> =
            theme_vars(":root{color-scheme:dark;--background:#000;--radius:8px;--font-sans:\"A b\",sans-serif}html{color:red}")
                .collect();
        assert_eq!(
            vars,
            [
                ("--background", "#000"),
                ("--radius", "8px"),
                ("--font-sans", "\"A b\",sans-serif"),
            ]
        );
        assert_eq!(theme_vars("html{color:red}").count(), 0);
    }

    #[test]
    fn a_real_themes_variables_all_have_a_name_the_helper_takes() {
        let theme = PageTheme::from_theme(&Theme::dark());
        let vars: Vec<_> = theme_vars(&theme.css).collect();
        assert!(vars.len() > 20, "{vars:?}");
        for (name, value) in vars {
            assert!(
                name.len() > 2
                    && name[2..]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "{name}"
            );
            assert!(value.len() <= 200, "{name}: {value}");
        }
    }

    #[test]
    fn a_preview_says_why_it_failed() {
        use crate::html_page::RenderError;
        assert!(preview_error(RenderError::TimedOut).contains("8 seconds"));
        assert_eq!(preview_error(RenderError::Failed("x".into())), "x");
        assert_eq!(
            preview_error(RenderError::Unsupported),
            crate::html_frame::unsupported_note()
        );
    }
}
