//! The Design view: one chat's HTML design in a dedicated web view, served
//! from `halterio-design://<chat>/<path>` (docs/design/design-canvas.md).
//! The shell's Design surface (`shell/design_pane.rs`) owns one per chat and
//! draws the toolbar; this entity hosts the page, its viewport and mode.
//!
//! The shell calls [`DesignView::open`] and subscribes to [`DesignEvent`]
//! (`Pick` for comment mode, `TextEdit` for edit mode). Agents'
//! screenshots go through [`DesignView::attach`] (a view that was never on
//! screen), [`DesignView::stage_offscreen`], [`DesignView::when_loaded`] and
//! [`DesignView::snapshot`]. The native view is a `WKWebView` on macOS
//! (`macos.rs`), WebView2 on Windows (`windows_webview.rs`) and WebKitGTK in
//! a helper process on Linux (`linux.rs`); elsewhere the view renders a note.

pub mod canvas_model;
#[cfg(target_os = "macos")]
mod fence;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod model;
pub mod source_edit;
pub mod tweaks;
#[cfg(windows)]
mod windows_webview;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;
#[cfg(windows)]
use windows_webview as native;

use crate::browser::model::Presentation;
use crate::html_page::PageTheme;
use crate::theme::Theme;
use gpui::{
    App, Context, EventEmitter, IntoElement, Render, SharedString, Task, WeakEntity, Window, div,
    prelude::*, px,
};
pub use model::{
    BridgeMessage, ConsoleMessage, DesignMode, ErrorMessage, LoadedMessage, PickMessage,
    SettledMessage, SnapshotLimits, TextEditMessage, ViewPolicy, Viewport,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// A reload waits this long for the page to say where it's scrolled, then
/// reloads without restoring it.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
const RELOAD_SCROLL_WAIT: Duration = Duration::from_millis(500);
/// A snapshot that hasn't come back by then is given up (a hung page).
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", windows)),
    allow(dead_code)
)]
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(12);

/// The note other platforms show in place of the preview.
pub const UNSUPPORTED_NOTE: &str = "The Design preview needs macOS, Windows or Linux.";

/// Whether this machine's web view still has every switch a page needs. It
/// answers at run time, where [`ViewPolicy::pages_supported`] answers for the
/// platform: private API can go in any OS update, and then no page runs.
pub(crate) fn page_host_ready() -> bool {
    #[cfg(target_os = "macos")]
    return macos::page_host_ready();
    #[cfg(not(target_os = "macos"))]
    true
}

/// WebKit's `CFBundleVersion`, once per run. `None` where there's no such thing
/// or it can't be read, which [`ViewPolicy::pages_supported`] takes as a no.
pub fn webkit_version() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        static VERSION: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        VERSION.get_or_init(macos::webkit_version).clone()
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// Connections the dead proxy's listener has seen. Any at all means a page got
/// past both fences inside WebContent.
#[cfg(feature = "html-page-fixture")]
pub fn fixture_fence_connections() -> usize {
    #[cfg(target_os = "macos")]
    return fence::connections();
    #[cfg(not(target_os = "macos"))]
    0
}

/// The WebKit features the last page view really turned off (the fixture).
#[cfg(feature = "html-page-fixture")]
pub static FIXTURE_FEATURES_OFF: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The renderer went idle: close its window, if it has one.
pub(crate) fn close_page_window() {
    #[cfg(target_os = "macos")]
    macos::close_render_window();
}

/// How many times a page's bytes were copied out to its view (the fixture).
#[cfg(feature = "html-page-fixture")]
pub static FIXTURE_PAGE_READS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// How many of a page's requests for itself were refused (the fixture).
#[cfg(feature = "html-page-fixture")]
pub static FIXTURE_PAGE_REFUSED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// How many context menus the macOS page view emptied (the fixture).
#[cfg(feature = "html-page-fixture")]
pub static FIXTURE_MENUS_EMPTIED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// How many `window.open`s the macOS UI delegate refused (the fixture).
#[cfg(feature = "html-page-fixture")]
pub static FIXTURE_POPUPS_REFUSED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// One file served to the design view.
#[derive(Debug, Clone)]
pub struct DesignAsset {
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Where the view's `halterio-design://` requests are answered from.
pub trait DesignAssetSource: 'static {
    fn read(&self, chat_id: &str, path: &str, cx: &mut App) -> Task<Result<DesignAsset, String>>;
}

/// The engine's `ReadDesignAsset` (`{chatId, path}` → `{mime, base64}`),
/// addressed to the device that holds the chat's checkout.
pub struct EngineAssetSource {
    pub state: WeakEntity<crate::state::AppState>,
}

impl DesignAssetSource for EngineAssetSource {
    fn read(&self, chat_id: &str, path: &str, cx: &mut App) -> Task<Result<DesignAsset, String>> {
        let Some(state) = self.state.upgrade() else {
            return Task::ready(Err("closed".into()));
        };
        let state = state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return Task::ready(Err(crate::user_error::engine_unavailable(state).into()));
        };
        let mut params = serde_json::json!({ "chatId": chat_id, "path": path });
        if let Some(device) = crate::files::client::FilesRequestContext::for_chat(state, chat_id)
            .and_then(|context| context.target_device_id)
        {
            params["targetDeviceId"] = device.into();
        }
        cx.background_spawn(async move {
            #[derive(serde::Deserialize)]
            struct Reply {
                mime: String,
                base64: String,
            }
            use base64::Engine as _;
            let value = engine
                .client()
                .call(halterio_rpc::methods::READ_DESIGN_ASSET, params)
                .await
                .map_err(|error| error.to_string())?;
            let reply: Reply = serde_json::from_value(value).map_err(|error| error.to_string())?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(reply.base64)
                .map_err(|error| error.to_string())?;
            Ok(DesignAsset {
                mime: reply.mime,
                bytes,
            })
        })
    }
}

/// The one file of a page's view.
struct PageSource {
    html: Arc<str>,
}

impl DesignAssetSource for PageSource {
    fn read(&self, chat_id: &str, path: &str, _cx: &mut App) -> Task<Result<DesignAsset, String>> {
        Task::ready(if chat_id == model::PAGE_CHAT && path == model::PAGE_PATH {
            #[cfg(feature = "html-page-fixture")]
            FIXTURE_PAGE_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(DesignAsset {
                mime: "text/html; charset=utf-8".into(),
                bytes: self.html.as_bytes().to_vec(),
            })
        } else {
            Err("not found".into())
        })
    }
}

/// Files from a local folder standing in for a checkout (the fixture).
#[cfg(feature = "design-fixture")]
pub struct LocalAssetSource {
    pub root: std::path::PathBuf,
}

#[cfg(feature = "design-fixture")]
impl DesignAssetSource for LocalAssetSource {
    fn read(&self, _chat_id: &str, path: &str, cx: &mut App) -> Task<Result<DesignAsset, String>> {
        // The engine's rule: only files under designs/.
        if !model::is_servable_path(path) {
            return Task::ready(Err("invalid path".into()));
        }
        let file = self.root.join(path);
        let mime = model::mime_for_path(path).to_string();
        cx.background_spawn(async move {
            std::fs::read(&file)
                .map(|bytes| DesignAsset { mime, bytes })
                .map_err(|error| error.to_string())
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DesignEvent {
    /// Path, title, loading or error changed.
    Changed,
    /// A validated helper message: console, error, loaded, pick, textEdit.
    Message(BridgeMessage),
    /// A page's link passed `model::may_open_external` and waits for the
    /// host: it opens only after a confirmation showing the URL.
    OpenLink(String),
    /// A page's link passed the same check, but it's past
    /// `model::PAGE_MAX_URL`, so it was dropped before it was copied. The host
    /// tells the reader, who clicked something and saw nothing happen.
    LinkTooLong,
}

/// Where the page was last drawn, in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageGeometry {
    /// The web view: the viewport preset's width, centred in `area`.
    pub web: gpui::Bounds<gpui::Pixels>,
    /// The page area of the pane (under the toolbar).
    pub area: gpui::Bounds<gpui::Pixels>,
    /// `pageZoom`: one CSS px is `zoom` points.
    pub zoom: f64,
}

impl PageGeometry {
    /// A rect from the page (CSS px, viewport-relative) in window points.
    pub fn page_to_window(&self, rect: model::Rect) -> gpui::Bounds<gpui::Pixels> {
        let zoom = self.zoom as f32;
        gpui::Bounds::new(
            gpui::point(
                self.web.origin.x + px(rect.x as f32 * zoom),
                self.web.origin.y + px(rect.y as f32 * zoom),
            ),
            gpui::size(px(rect.width as f32 * zoom), px(rect.height as f32 * zoom)),
        )
    }
}

/// A PNG of the design (`snapshot`), with its pixel size.
#[derive(Debug, Clone)]
pub struct DesignSnapshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub struct DesignView {
    chat_id: String,
    /// The design the view shows: the one opened, then the design file the
    /// main frame last committed to (a link between designs moves it).
    path: Option<String>,
    /// The main frame committed to a file of the chat's that isn't a design
    /// (an asset, a text file): shown, but nothing is edited, tweaked or
    /// cited until the view is back on a design.
    off_design: Option<String>,
    /// The checkout path the main frame last committed to (`path` or
    /// `off_design`); `None` until the open design's first commit.
    current: Option<String>,
    /// The user's last key or pointer press in the page, and the last link
    /// opened in the system browser (`model::may_open_external`).
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    last_gesture: Option<Instant>,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    last_external: Option<Instant>,
    /// Scheme requests waiting for a slot, and how many are being read
    /// (at most `model::MAX_ASSET_REQUESTS`).
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    asset_queue: VecDeque<(u64, String)>,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    assets_reading: usize,
    title: String,
    loading: bool,
    error: Option<String>,
    viewport: Viewport,
    mode: DesignMode,
    presentation: Presentation,
    resize_inset: gpui::Pixels,
    right_occlusion: gpui::Pixels,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    source: Rc<dyn DesignAssetSource>,
    /// Opened before the native view existed; loaded on the next render.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    pending_load: bool,
    /// A load or reload was asked for and hasn't started: a `Finished` now
    /// belongs to the page before it.
    awaiting_start: bool,
    /// [`Self::when_loaded`] callers, answered when the page finishes.
    load_waiters: Vec<futures::channel::oneshot::Sender<Result<(), String>>>,
    /// Written each time the page is placed on screen.
    geometry: Rc<Cell<Option<PageGeometry>>>,
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    policy: ViewPolicy,
    /// A page's appearance, for its native view.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    page_dark: Option<bool>,
    /// The renderer's page: its size in CSS px, laid out before it loads, and
    /// the app window's scale.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "linux", windows)),
        allow(dead_code)
    )]
    page_stage: Option<(f32, f32, f32)>,
    /// The web process died under the view.
    crashed: bool,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native: Option<native::NativeDesign>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native_tx: native::Sender,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    _native_task: Task<()>,
    /// The page's pointer cursor (Windows: GPUI owns the cursor).
    #[cfg(windows)]
    page_cursor: gpui::CursorStyle,
    /// Where an app shortcut pressed in the page is dispatched (Windows).
    #[cfg(windows)]
    window: Option<gpui::AnyWindowHandle>,
    /// Linux: GPUI routes the keyboard; the page has it while this does.
    #[cfg(target_os = "linux")]
    focus: gpui::FocusHandle,
}

impl EventEmitter<DesignEvent> for DesignView {}

impl DesignView {
    pub fn new(chat_id: String, source: Rc<dyn DesignAssetSource>, cx: &mut Context<Self>) -> Self {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let (native_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let native_task = cx.spawn(
            async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(event) = events.recv().await {
                    if this
                        .update(cx, |this, cx| this.on_native_event(event, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            },
        );
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = cx;
        Self {
            chat_id,
            path: None,
            off_design: None,
            current: None,
            last_gesture: None,
            last_external: None,
            asset_queue: VecDeque::new(),
            assets_reading: 0,
            title: String::new(),
            loading: false,
            error: None,
            viewport: Viewport::Fit,
            mode: DesignMode::Browse,
            presentation: Presentation::Hidden,
            resize_inset: px(0.0),
            right_occlusion: px(0.0),
            source,
            pending_load: false,
            awaiting_start: false,
            load_waiters: Vec::new(),
            geometry: Rc::new(Cell::new(None)),
            policy: ViewPolicy::Design,
            page_dark: None,
            page_stage: None,
            crashed: false,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native_tx,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            _native_task: native_task,
            #[cfg(windows)]
            page_cursor: gpui::CursorStyle::Arrow,
            #[cfg(windows)]
            window: None,
            #[cfg(target_os = "linux")]
            focus: cx.focus_handle(),
        }
    }

    /// A view of one page under `ViewPolicy::Page`. It serves `html` at
    /// `model::PAGE_PATH` and nothing else. Links it opens arrive as
    /// [`DesignEvent::OpenLink`], for the host to confirm.
    pub fn for_page(html: Arc<str>, theme: &PageTheme, cx: &mut Context<Self>) -> Self {
        Self::page(html, theme, false, cx)
    }

    /// [`Self::for_page`] for the renderer: hosted off screen, `width`×`height`
    /// CSS px from the start, so its scripts never see a view of no size.
    pub(crate) fn for_render(
        html: Arc<str>,
        theme: &PageTheme,
        stage: (f32, f32),
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::page(html, theme, true, cx);
        view.page_stage = Some((stage.0, stage.1, scale));
        view
    }

    fn page(html: Arc<str>, theme: &PageTheme, offscreen: bool, cx: &mut Context<Self>) -> Self {
        let source = Rc::new(PageSource { html });
        let mut view = Self::new(model::PAGE_CHAT.to_string(), source, cx);
        view.policy = ViewPolicy::Page {
            world_script: theme.world_script(),
            offscreen,
        };
        view.page_dark = Some(theme.dark);
        view.path = Some(model::PAGE_PATH.to_string());
        view.loading = true;
        view.pending_load = true;
        view.awaiting_start = true;
        view
    }

    /// End the web process now. Safe on a hung page. Freeing a view doesn't
    /// stop a spinning page (docs/design/inline-html.md §4.2), so a page's
    /// host also does this when it's dropped.
    pub fn kill(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.kill();
        }
        self.finish_waiters(Err("The page was closed.".into()));
    }

    /// Run `script` in the helper's private world.
    pub(crate) fn run_in_world(&self, script: &str) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.run_in_world(script);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = script;
    }

    /// Whether an activated link may go further, using up the gesture behind
    /// it: one gesture, one link.
    fn take_link_gesture(&mut self) -> bool {
        let now = Instant::now();
        let age = |at: Option<Instant>| at.map(|at| now.saturating_duration_since(at));
        let may_open = model::may_open_external(
            self.presented(),
            age(self.last_gesture),
            age(self.last_external),
        );
        if may_open {
            self.last_external = Some(now);
            self.last_gesture = None;
        }
        may_open
    }

    /// The web process died under the view (not [`Self::kill`], or not only).
    pub(crate) fn crashed(&self) -> bool {
        self.crashed
    }

    /// The web process's id, where the fixture can see it.
    #[cfg(feature = "html-page-fixture")]
    pub fn fixture_web_process(&self) -> Option<i64> {
        #[cfg(target_os = "macos")]
        return self.native.as_ref()?.fixture_web_process();
        #[cfg(not(target_os = "macos"))]
        None
    }

    /// A right click on the page, as the view would get one.
    #[cfg(feature = "html-page-fixture")]
    pub fn fixture_right_click(&self) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.fixture_right_click();
        }
    }

    /// A left click on the page, as the view would get one.
    #[cfg(feature = "html-page-fixture")]
    pub fn fixture_left_click(&self) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.fixture_left_click();
        }
    }

    /// Whether the view would show a preview of a link.
    #[cfg(feature = "html-page-fixture")]
    pub fn fixture_link_preview(&self) -> Option<bool> {
        #[cfg(target_os = "macos")]
        return self.native.as_ref().map(|native| native.fixture_link_preview());
        #[cfg(not(target_os = "macos"))]
        None
    }

    pub fn chat_id(&self) -> &str {
        &self.chat_id
    }
    /// The design the view shows (see [`Self::design_path`] for edits).
    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }
    /// The design to edit, tweak, cite or export: [`Self::path`], unless
    /// the page navigated to a file that isn't a design.
    pub fn design_path(&self) -> Option<&str> {
        self.path.as_deref().filter(|_| self.off_design.is_none())
    }
    /// The file the page shows when it isn't a design (a link to an asset).
    pub fn off_design(&self) -> Option<&str> {
        self.off_design.as_deref()
    }
    /// The checkout path the page shows now (before the first commit, the
    /// design being opened).
    pub fn current_path(&self) -> Option<&str> {
        self.current.as_deref().or(self.path.as_deref())
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn loading(&self) -> bool {
        self.loading
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }
    pub fn mode(&self) -> DesignMode {
        self.mode
    }

    /// Show `path` (checkout-relative, e.g. `designs/landing.html`), at
    /// `viewport` if given. The page loads once the view is on screen.
    pub fn open(&mut self, path: &str, viewport: Option<Viewport>, cx: &mut Context<Self>) {
        if let Some(viewport) = viewport {
            self.viewport = viewport;
        }
        if let Err(error) = model::design_url(&self.chat_id, path) {
            let message = format!("Can’t open {path}: {error}");
            self.finish_waiters(Err(message.clone()));
            self.error = Some(message);
            cx.emit(DesignEvent::Changed);
            cx.notify();
            return;
        }
        self.path = Some(path.to_string());
        self.off_design = None;
        self.current = None;
        self.title.clear();
        self.error = None;
        self.loading = true;
        self.pending_load = true;
        self.awaiting_start = true;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        self.load_pending();
        cx.emit(DesignEvent::Changed);
        cx.notify();
    }

    /// Reload the open design, keeping its scroll position.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.path.is_none() {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            if self.error.take().is_some() {
                self.pending_load = true;
                self.load_pending();
            } else if let Some(token) = native.reload() {
                // A page too busy to say where it's scrolled still reloads.
                cx.spawn(
                    async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        cx.background_executor().timer(RELOAD_SCROLL_WAIT).await;
                        let _ = this.update(cx, |this, _| {
                            if let Some(native) = &this.native {
                                native.reload_now(token);
                            }
                        });
                    },
                )
                .detach();
            }
            self.loading = true;
            self.awaiting_start = true;
        }
        cx.emit(DesignEvent::Changed);
        cx.notify();
    }

    pub fn set_viewport(&mut self, viewport: Viewport, cx: &mut Context<Self>) {
        if self.viewport != viewport {
            self.viewport = viewport;
            cx.notify();
        }
    }

    pub fn set_mode(&mut self, mode: DesignMode, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.set_mode(mode);
        }
        cx.notify();
    }

    /// Set a CSS custom property on the page's root (`@tweak` sliders).
    pub fn set_var(&self, name: &str, value: &str) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.set_var(name, value);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = (name, value);
    }

    /// The page is on screen (not hidden by another chat, surface or a
    /// closed pane).
    pub fn presented(&self) -> bool {
        self.presentation != Presentation::Hidden
    }

    /// Where the page was last drawn; `None` before it ever was.
    pub fn geometry(&self) -> Option<PageGeometry> {
        self.geometry.get()
    }

    /// Create the native view now, without waiting to be on screen (an
    /// agent's screenshot of a chat that isn't showing). It loads the open
    /// design and stays hidden until the pane shows it.
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        self.ensure_native(window, cx);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = (window, cx);
    }

    /// While the page isn't on screen, lay it out at `viewport` (the pane's
    /// last size for Fit) so a snapshot shows what the user would see there.
    /// Does nothing on screen, where the pane decides.
    pub fn stage_offscreen(&mut self, viewport: Viewport) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if !self.presented()
            && let Some(native) = &self.native
        {
            let last = self.geometry.get().map(|geometry| {
                let zoom = geometry.zoom.max(0.05) as f32;
                (
                    f32::from(geometry.web.size.width) / zoom,
                    f32::from(geometry.area.size.height) / zoom,
                )
            });
            let (width, height) = model::offscreen_size(viewport, last);
            native.stage_offscreen(f64::from(width), f64::from(height));
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = viewport;
    }

    /// Resolves once the open design has finished loading (now, if it has),
    /// or with the reason it can't, after at most `timeout`.
    pub fn when_loaded(
        &mut self,
        timeout: Duration,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if self.path.is_none() {
            return Task::ready(Err("No design is open.".into()));
        }
        if let Some(error) = &self.error {
            return Task::ready(Err(error.clone()));
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let started = self.native.is_some();
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let started = false;
        if started && !self.loading && !self.awaiting_start && !self.pending_load {
            return Task::ready(Ok(()));
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        // Callers that gave up (timed out) don't need an answer.
        self.load_waiters.retain(|waiter| !waiter.is_canceled());
        self.load_waiters.push(tx);
        let timer = cx.background_executor().timer(timeout);
        cx.background_spawn(async move {
            use futures::FutureExt as _;
            futures::select! {
                result = rx.fuse() => result.unwrap_or_else(|_| Err("The design view closed.".into())),
                _ = timer.fuse() => Err(format!(
                    "The design didn’t finish loading within {} s.",
                    timeout.as_secs()
                )),
            }
        })
    }

    fn finish_waiters(&mut self, result: Result<(), String>) {
        for waiter in self.load_waiters.drain(..) {
            let _ = waiter.send(result.clone());
        }
    }

    /// Outline `selector`'s element and keep it outlined (`None` releases).
    pub fn highlight(&self, selector: Option<&str>) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.highlight(selector);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = selector;
    }

    /// Give the keyboard back to GPUI if the page has it.
    pub fn release_focus(&self) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.release_focus();
        }
    }

    /// A PNG of the open design: what's visible, or the whole page, drawn
    /// at the page's own scale within [`SnapshotLimits::for_capture`].
    pub fn snapshot(
        &self,
        full_page: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<DesignSnapshot, String>> {
        self.snapshot_within(full_page, SnapshotLimits::for_capture(full_page), cx)
    }

    /// [`Self::snapshot`] within other limits (the canvas's thumbnails).
    pub fn snapshot_within(
        &self,
        full_page: bool,
        limits: SnapshotLimits,
        cx: &mut Context<Self>,
    ) -> Task<Result<DesignSnapshot, String>> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let Some(native) = &self.native else {
                return Task::ready(Err("The design isn't open on screen.".into()));
            };
            let (tx, rx) = futures::channel::oneshot::channel();
            let id = native.snapshot(
                full_page,
                limits,
                Box::new(move |result| {
                    let _ = tx.send(result);
                }),
            );
            let timer = cx.background_executor().timer(SNAPSHOT_TIMEOUT);
            cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    use futures::FutureExt as _;
                    let result = futures::select! {
                        result = rx.fuse() => result,
                        _ = timer.fuse() => {
                            // Let the snapshots queued behind it go.
                            let _ = this.update(cx, |this, _| {
                                if let Some(native) = &this.native {
                                    native.abandon_snapshot(id);
                                }
                            });
                            return Err("The design didn’t render in time.".to_string());
                        }
                    };
                    let raw = result.map_err(|_| "The snapshot was cancelled.".to_string())??;
                    // A noisy page takes a while to encode.
                    let png = cx
                        .background_spawn(async move { native::encode_snapshot(raw) })
                        .await?;
                    let (width, height) =
                        model::png_dimensions(&png).ok_or("The snapshot isn't a PNG.")?;
                    Ok(DesignSnapshot { png, width, height })
                },
            )
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = (full_page, limits, cx);
            Task::ready(Err(UNSUPPORTED_NOTE.into()))
        }
    }

    /// A PDF of the open design's whole page.
    pub fn pdf(&self, cx: &mut Context<Self>) -> Task<Result<Vec<u8>, String>> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            let Some(native) = &self.native else {
                return Task::ready(Err("The design isn't open on screen.".into()));
            };
            let (tx, rx) = futures::channel::oneshot::channel();
            native.pdf(Box::new(move |result| {
                let _ = tx.send(result);
            }));
            cx.background_spawn(async move {
                rx.await
                    .map_err(|_| "The PDF export was cancelled.".to_string())?
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = cx;
            Task::ready(Err(UNSUPPORTED_NOTE.into()))
        }
    }

    pub fn set_presentation(&mut self, presentation: Presentation, cx: &mut Context<Self>) {
        if self.presentation == presentation {
            return;
        }
        self.presentation = presentation;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.present(presentation);
        }
        cx.notify();
    }

    /// The overlapping part of the shell's divider stays GPUI's.
    pub fn set_resize_inset(&mut self, inset: gpui::Pixels, cx: &mut Context<Self>) {
        if self.resize_inset != inset {
            self.resize_inset = inset;
            cx.notify();
        }
    }

    /// Crop a GPUI overlay on the right out of the native page.
    pub fn set_right_occlusion(&mut self, width: gpui::Pixels, cx: &mut Context<Self>) {
        if self.right_occlusion != width {
            self.right_occlusion = width;
            cx.notify();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn load_pending(&mut self) {
        let (Some(native), Some(path)) = (&self.native, &self.path) else {
            return;
        };
        if !self.pending_load {
            return;
        }
        self.pending_load = false;
        let result = model::design_url(&self.chat_id, path)
            .map_err(|error| error.to_string())
            .and_then(|url| native.load(&url));
        if let Err(error) = result {
            // The agent that asked gets the detail; the person gets a sentence.
            self.finish_waiters(Err(format!("Couldn’t open this design: {error}")));
            self.error = Some(crate::user_error::describe("open this design", &error));
            self.loading = false;
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn ensure_native(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.native.is_some() || self.path.is_none() {
            return;
        }
        // The last gate before a page's scripts run, whoever opened it.
        if matches!(self.policy, ViewPolicy::Page { .. })
            && !(ViewPolicy::pages_supported() && page_host_ready())
        {
            if self.error.is_none() {
                let message = "Pages can’t run on this device.".to_string();
                self.finish_waiters(Err(message.clone()));
                self.error = Some(message);
                self.loading = false;
                cx.emit(DesignEvent::Changed);
            }
            return;
        }
        #[cfg(windows)]
        {
            self.window = Some(window.window_handle());
        }
        match native::NativeDesign::new(
            window,
            &self.chat_id,
            &self.policy,
            self.native_tx.clone(),
        ) {
            Ok(native) => {
                native.present(self.presentation);
                if let Some(dark) = self.page_dark {
                    native.set_dark(dark);
                }
                if let Some((width, height, scale)) = self.page_stage {
                    native.set_render_scale(scale);
                    native.stage_offscreen(f64::from(width), f64::from(height));
                }
                self.native = Some(native);
                self.load_pending();
            }
            Err(error) => {
                self.finish_waiters(Err(format!("The design view couldn’t start: {error}")));
                self.error = Some(crate::user_error::describe("start the design view", &error));
                self.loading = false;
                cx.emit(DesignEvent::Changed);
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn on_native_event(&mut self, event: native::NativeEvent, cx: &mut Context<Self>) {
        use native::NativeEvent;
        match event {
            NativeEvent::Asset { task, path } => {
                self.asset_queue.push_back((task, path));
                self.pump_assets(cx);
            }
            NativeEvent::Message(raw) => match model::parse_message(&raw) {
                Ok(BridgeMessage::Gesture) => self.last_gesture = Some(Instant::now()),
                Ok(message) => {
                    if let BridgeMessage::Loaded(loaded) = &message {
                        self.title = loaded.title.clone();
                        self.loading = false;
                        if !self.awaiting_start {
                            self.finish_waiters(Ok(()));
                        }
                        if let Some(native) = &self.native {
                            native.loaded(self.mode);
                        }
                        cx.emit(DesignEvent::Changed);
                        cx.notify();
                    }
                    cx.emit(DesignEvent::Message(message));
                }
                Err(error) => tracing::debug!(?error, "design message dropped"),
            },
            NativeEvent::OpenExternal(url) => {
                if self.take_link_gesture() {
                    match self.policy {
                        ViewPolicy::Design => cx.open_url(&url),
                        // A page's links go out only after a confirmation
                        // showing the URL, which is its host's to ask for.
                        ViewPolicy::Page { .. } => cx.emit(DesignEvent::OpenLink(url)),
                    }
                } else {
                    tracing::debug!(%url, "design link not opened: no recent click in a visible page");
                }
            }
            // The same gate, so a script clicking a huge link in a loop gets
            // nothing, and a reader who clicked one is told.
            #[cfg(target_os = "macos")]
            NativeEvent::LinkTooLong => {
                if self.take_link_gesture() {
                    cx.emit(DesignEvent::LinkTooLong);
                }
            }
            NativeEvent::Committed(url) => self.committed(&url, cx),
            NativeEvent::Crashed => self.crashed = true,
            NativeEvent::Started => {
                self.loading = true;
                self.awaiting_start = false;
                cx.emit(DesignEvent::Changed);
                cx.notify();
            }
            NativeEvent::Finished => {
                self.loading = false;
                if !self.awaiting_start {
                    self.finish_waiters(Ok(()));
                }
                if let Some(native) = &self.native {
                    native.finished();
                }
                cx.emit(DesignEvent::Changed);
                cx.notify();
            }
            NativeEvent::Failed(message) => {
                self.loading = false;
                self.awaiting_start = false;
                self.finish_waiters(Err(message.clone()));
                self.error = Some(crate::user_error::describe("show this design", &message));
                if let Some(native) = &self.native {
                    native.failed();
                }
                cx.emit(DesignEvent::Changed);
                cx.notify();
            }
            #[cfg(windows)]
            NativeEvent::Key(keystroke) => {
                // The page had the keyboard; the shortcut is the app's.
                if let (true, Some(window), Some(native)) =
                    (self.presented(), self.window, &self.native)
                {
                    native.release_focus();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, cx| {
                            window.dispatch_keystroke(keystroke, cx);
                        });
                    });
                }
            }
            #[cfg(windows)]
            NativeEvent::Cursor(style) => {
                if self.page_cursor != style {
                    self.page_cursor = style;
                    cx.notify();
                }
            }
            #[cfg(target_os = "linux")]
            NativeEvent::Frame => cx.notify(),
            #[cfg(target_os = "linux")]
            NativeEvent::Reply(reply) => {
                if let Some(native) = &self.native {
                    native.reply(reply);
                }
                cx.notify();
            }
            #[cfg(target_os = "linux")]
            NativeEvent::Clipboard(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    /// The main frame committed to `url`: follow a link to another design
    /// (edits, tweaks and comments go to that file now), or note that the
    /// page shows a file that isn't one.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn committed(&mut self, url: &str, cx: &mut Context<Self>) {
        let (path, off_design) = match model::committed_page(url, &self.chat_id) {
            model::CommittedPage::Design(path) => (Some(path), None),
            model::CommittedPage::OffDesign(path) => (None, Some(path)),
            // about:blank and the like: nothing of the chat's is showing.
            model::CommittedPage::Foreign => return,
        };
        self.current = path.clone().or_else(|| off_design.clone());
        let changed = off_design != self.off_design
            || path
                .as_ref()
                .is_some_and(|path| Some(path) != self.path.as_ref());
        if let Some(path) = path {
            self.path = Some(path);
        }
        self.off_design = off_design;
        if changed {
            cx.emit(DesignEvent::Changed);
            cx.notify();
        }
    }

    /// Answer queued scheme requests, at most `model::MAX_ASSET_REQUESTS` at
    /// a time; requests WebKit stopped meanwhile are skipped.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn pump_assets(&mut self, cx: &mut Context<Self>) {
        while self.assets_reading < model::MAX_ASSET_REQUESTS {
            let Some((task, path)) = self.asset_queue.pop_front() else {
                return;
            };
            if !self
                .native
                .as_ref()
                .is_some_and(|native| native.wants_asset(task))
            {
                continue;
            }
            self.assets_reading += 1;
            let read = self.source.read(&self.chat_id, &path, cx);
            cx.spawn(
                async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let result = read.await.map(|asset| (asset.mime, asset.bytes));
                    if let Err(error) = &result {
                        tracing::debug!(%path, %error, "design asset unavailable");
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.assets_reading = this.assets_reading.saturating_sub(1);
                        if let Some(native) = &this.native {
                            native.respond(task, result);
                        }
                        this.pump_assets(cx);
                    });
                },
            )
            .detach();
        }
    }

    fn note(theme: &Theme, title: Option<&str>, body: &str) -> gpui::AnyElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .max_w(px(320.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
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
                            .text_color(theme.text_muted)
                            .child(SharedString::from(body.to_string())),
                    ),
            )
            .into_any_element()
    }

    #[cfg(feature = "design-fixture")]
    pub fn fixture_eval(&self, script: &str) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.fixture_eval(script);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = script;
    }

    /// Pick `selector`'s element as a click in comment mode would: the
    /// helper builds the same `pick` message, which takes the normal path.
    #[cfg(feature = "design-fixture")]
    pub fn fixture_pick(&self, selector: &str) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let (Some(native), Ok(selector)) = (&self.native, serde_json::to_string(selector)) {
            native.fixture_message(
                &format!(
                    "(() => {{ const el = document.querySelector({selector}); \
                     el.scrollIntoView({{ block: 'center' }}); \
                     const r = el.getBoundingClientRect(); \
                     return JSON.stringify({{ type: 'pick', \
                       selector: __halterioDesign.selectorFor(el), tag: el.localName, \
                       text: el.innerText.trim().slice(0, 1000), html: el.outerHTML.slice(0, 2048), \
                       rect: {{ x: Math.round(r.left), y: Math.round(r.top), \
                         width: Math.round(r.width), height: Math.round(r.height) }} }}); }})()"
                ),
                self.native_tx.clone(),
            );
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = selector;
    }
}

impl Render for DesignView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let body = div()
            .id("design-page")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.wash(0.035));
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = window;
            body.child(Self::note(&theme, None, UNSUPPORTED_NOTE))
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            self.ensure_native(window, cx);
            if let Some(error) = &self.error {
                return body.child(Self::note(&theme, Some("Couldn’t show this design"), error));
            }
            if self.native.is_none() {
                return body;
            }
            let loading = self.loading && self.title.is_empty();
            #[cfg(target_os = "macos")]
            let body = self.macos_page(body);
            #[cfg(windows)]
            let body = self.windows_page(body, cx);
            #[cfg(target_os = "linux")]
            let body = self.linux_page(body, window, cx);
            body.when(loading, |el| {
                el.child(Self::note(&theme, None, "Loading the design…"))
            })
        }
    }
}

#[cfg(target_os = "macos")]
impl DesignView {
    /// The page is a native view under GPUI's overlay plane, synced on
    /// present to where this element is drawn.
    fn macos_page(&self, body: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
        let Some(native) = &self.native else {
            return body;
        };
        let host = Rc::downgrade(&native.handle());
        let geometry = self.geometry.clone();
        let viewport = self.viewport;
        let resize_inset = self.resize_inset;
        let right_occlusion = self.right_occlusion;
        body.child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let mut mask = window.content_mask().bounds;
                    let right = (window.viewport_size().width - right_occlusion).max(mask.left());
                    mask.size.width = mask.size.width.min(right - mask.left());
                    let layout = model::viewport_layout(f32::from(bounds.size.width), viewport);
                    let mut web = bounds;
                    web.size.width = px(layout.width);
                    web.origin.x = bounds.origin.x + (bounds.size.width - web.size.width) / 2.0;
                    geometry.set(Some(PageGeometry {
                        web,
                        area: bounds.intersect(&mask),
                        zoom: layout.zoom,
                    }));
                    let dragging = cx.has_active_drag();
                    window.on_present(move || {
                        if let Some(host) = host.upgrade() {
                            host.borrow_mut()
                                .sync(web, mask, dragging, resize_inset, layout.zoom);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}
