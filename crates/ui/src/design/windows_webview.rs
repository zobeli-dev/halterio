//! Windows boundary for the Design view: a WebView2 page of its own, never
//! the general browser's. It lives in a WebView2 environment of its own (its
//! own user-data folder, with the `halterio-design` scheme registered), is
//! InPrivate in a profile of its own (nothing persists or is shared), answers
//! the scheme through `WebResourceRequested`, refuses navigation outside the
//! chat's designs, and talks to its helper script only in an isolated world
//! (docs/design/design-canvas.md §3).
//!
//! WebView2 has no content worlds of its own, so the helper's world comes
//! from the DevTools protocol: `Page.addScriptToEvaluateOnNewDocument` with
//! a `worldName` runs `bridge.js` in an isolated world, and
//! `Runtime.addBinding` gives only contexts of that name the function it
//! posts with ([`model::BINDING_NAME`]). Messages are taken only from that
//! world in the main frame; the app's calls into the helper run there too.
//!
//! Hosting is the browser's (`browser/windows_webview.rs`): the page is a
//! DirectComposition visual in GPUI's overlay plane's layer, GPUI keeps the
//! pointer and forwards what reaches the page, and the page has the keyboard
//! while focused. Native callbacks only enqueue [`NativeEvent`]s.
//!
//! An agent's inline page (`ViewPolicy::Page`) is hostile and lives in an
//! environment of its own: `AdditionalBrowserArguments` is per environment, and
//! Design needs `https` (docs/design/inline-html.md §4.6). None of this has
//! run on Windows, so `ViewPolicy::pages_supported` is false here until
//! `html-page-fixture` passes. Its arguments stop every name resolving, which
//! is also what keeps Chromium's preconnects off the network.

use super::model::{self, NavDecision, ViewPolicy};
use crate::browser::model::Presentation;
use gpui::{Bounds, CursorStyle, Keystroke, Modifiers, MouseButton, Pixels, Point, Window};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    ContentLoadingEventHandler, CoreWebView2CustomSchemeRegistration,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, DownloadStartingEventHandler,
    LaunchingExternalUriSchemeEventHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    PrintToPdfStreamCompletedHandler, ProcessFailedEventHandler, WebResourceRequestedEventHandler,
    take_pwstr,
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::{Direct2D::Common::D2D_RECT_F, DirectComposition::*},
        System::Com::{IStream, STREAM_SEEK_SET},
        UI::{
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
                VK_RWIN, VK_SHIFT,
            },
            Shell::SHCreateMemStream,
            WindowsAndMessaging::IsChild,
        },
    },
    core::{HSTRING, Interface, PWSTR},
};

const BRIDGE_JS: &str = include_str!("bridge.js");
const RELAY_JS: &str = include_str!("relay.js");
/// Full-page snapshots and PDFs stop here (CSS px), like a very long page.
const MAX_CAPTURE_HEIGHT: f64 = 16_384.0;
/// What a capture needs to know about the page, read in the helper's world.
const METRICS_JS: &str = "JSON.stringify({ x: window.scrollX, y: window.scrollY, \
     width: window.innerWidth, height: window.innerHeight, \
     layoutWidth: document.documentElement ? document.documentElement.clientWidth : window.innerWidth, \
     docHeight: Math.max(document.documentElement ? document.documentElement.scrollHeight : 0, \
       document.body ? document.body.scrollHeight : 0) })";

pub(super) type Sender = tokio::sync::mpsc::UnboundedSender<NativeEvent>;

/// A snapshot as it crosses to the view: already a PNG, from DevTools.
pub(super) type RawSnapshot = Vec<u8>;

pub(super) fn encode_snapshot(raw: RawSnapshot) -> Result<Vec<u8>, String> {
    Ok(raw)
}

pub(super) enum NativeEvent {
    /// The page asked for `path`; answer with [`NativeDesign::respond`].
    Asset {
        task: u64,
        path: String,
    },
    /// A raw helper message, not yet validated.
    Message(String),
    /// An activated `http(s)` link, for the system browser (if the user
    /// just clicked: see `model::may_open_external`).
    OpenExternal(String),
    /// The main frame committed to a new document at this URL.
    Committed(String),
    Started,
    Finished,
    Failed(String),
    /// The web process died; a `Failed` follows.
    Crashed,
    /// An app shortcut pressed while the page had the keyboard.
    Key(Keystroke),
    /// The page's pointer cursor (GPUI owns the cursor).
    Cursor(CursorStyle),
}

// ---- environment ---------------------------------------------------------------

type EnvironmentWaiter = Box<dyn FnOnce(Result<ICoreWebView2Environment, String>)>;

enum Environment {
    Idle,
    Pending(Vec<EnvironmentWaiter>),
    Ready(ICoreWebView2Environment),
}

thread_local! {
    /// One browser process for every design view of the app, separate from
    /// the browser's: its options (the custom scheme) differ, and WebView2
    /// wants one set of options per user-data folder.
    static ENVIRONMENT: RefCell<Environment> = const { RefCell::new(Environment::Idle) };
    /// Another for pages, whose arguments cut off the network.
    static PAGE_ENVIRONMENT: RefCell<Environment> = const { RefCell::new(Environment::Idle) };
}

/// What an environment is for: each has its own process, folder and options.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Design,
    Page,
}

impl Purpose {
    fn of(policy: &ViewPolicy) -> Self {
        match policy {
            ViewPolicy::Design => Self::Design,
            ViewPolicy::Page { .. } => Self::Page,
        }
    }

    fn environment(self) -> &'static std::thread::LocalKey<RefCell<Environment>> {
        match self {
            Self::Design => &ENVIRONMENT,
            Self::Page => &PAGE_ENVIRONMENT,
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Design => FOLDER,
            Self::Page => PAGE_FOLDER,
        }
    }
}

fn with_environment(purpose: Purpose, done: EnvironmentWaiter) {
    enum Next {
        Now(Result<ICoreWebView2Environment, String>, EnvironmentWaiter),
        Wait,
        Start,
    }
    let mut done = Some(done);
    let next = purpose.environment().with_borrow_mut(|state| match state {
        Environment::Ready(environment) => {
            Next::Now(Ok(environment.clone()), done.take().expect("waiter"))
        }
        Environment::Pending(waiters) => {
            waiters.extend(done.take());
            Next::Wait
        }
        Environment::Idle => {
            *state = Environment::Pending(done.take().into_iter().collect());
            Next::Start
        }
    });
    match next {
        Next::Now(result, done) => done(result),
        Next::Wait => {}
        Next::Start => create_environment(purpose, false),
    }
}

/// Settle the environment being created; a failure leaves it to be tried
/// again by the next design view (the runtime may have been installed).
fn environment_ready(purpose: Purpose, outcome: Result<ICoreWebView2Environment, String>) {
    let waiters = purpose.environment().with_borrow_mut(|state| {
        let next = match &outcome {
            Ok(environment) => Environment::Ready(environment.clone()),
            Err(_) => Environment::Idle,
        };
        match std::mem::replace(state, next) {
            Environment::Pending(waiters) => waiters,
            _ => Vec::new(),
        }
    });
    for waiter in waiters {
        waiter(outcome.clone());
    }
}

/// The browser process exited: the next design view starts a new one.
fn forget_environment(environment: &ICoreWebView2Environment) {
    for purpose in [Purpose::Design, Purpose::Page] {
        purpose.environment().with_borrow_mut(|state| {
            if matches!(state, Environment::Ready(ready) if ready == environment) {
                *state = Environment::Idle;
            }
        });
    }
}

/// A folder another process still holds (a second Halterio) answers
/// ERROR_BUSY; this process then uses one of its own.
fn is_busy(error: &windows::core::Error) -> bool {
    error.code() == windows::core::HRESULT(0x8007_00AA_u32 as i32)
}

const FOLDER: &str = "halterio-webview2-design";
const PAGE_FOLDER: &str = "halterio-webview2-html";
/// The CSP doesn't cover Chromium's DNS prefetch, preconnects or WebRTC: no
/// name resolves, and WebRTC can't use UDP. Unproved until the fixture runs
/// here, `disable_non_proxied_udp` against the STUN listener in particular.
const PAGE_ARGUMENTS: &str = "--host-resolver-rules=\"MAP * ~NOTFOUND\" \
     --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
     --autoplay-policy=document-user-activation-required";

fn user_data_folder(purpose: Purpose, own: bool) -> std::path::PathBuf {
    let temp = std::env::temp_dir();
    let folder = purpose.folder();
    if !own {
        return temp.join(folder);
    }
    // Folders of processes that have exited go; a live one's stays.
    let pid = std::process::id();
    let sweep = temp.clone();
    std::thread::spawn(move || {
        let prefix = format!("{folder}-");
        for entry in std::fs::read_dir(&sweep).into_iter().flatten().flatten() {
            let owner = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(&prefix))
                .and_then(|owner| owner.parse::<u32>().ok());
            if let Some(owner) = owner
                && owner != pid
                && !process_alive(owner)
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
    temp.join(format!("{folder}-{pid}"))
}

fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut code = 0u32;
        let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32;
        CloseHandle(process);
        alive
    }
}

fn environment_options(purpose: Purpose) -> ICoreWebView2EnvironmentOptions {
    // `halterio-design://<chat>/<path>`: an origin per chat, treated as
    // secure so the page gets the APIs an https page would.
    let scheme = CoreWebView2CustomSchemeRegistration::new(model::SCHEME.to_string());
    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        scheme.set_treat_as_secure(true);
        scheme.set_has_authority_component(true);
        options.set_scheme_registrations(vec![Some(scheme.into())]);
        if purpose == Purpose::Page {
            options.set_additional_browser_arguments(PAGE_ARGUMENTS.to_string());
        }
    }
    options.into()
}

fn create_environment(purpose: Purpose, own: bool) {
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, environment| {
            match result.and_then(|()| environment.ok_or_else(windows::core::Error::empty)) {
                Ok(environment) => environment_ready(purpose, Ok(environment)),
                Err(error) if !own && is_busy(&error) => create_environment(purpose, true),
                Err(error) => environment_ready(purpose, Err(runtime_error(&error))),
            }
            Ok(())
        },
    ));
    let created = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            None,
            &HSTRING::from(user_data_folder(purpose, own).to_string_lossy().as_ref()),
            &environment_options(purpose),
            &handler,
        )
    };
    match created {
        Ok(()) => {}
        Err(error) if !own && is_busy(&error) => create_environment(purpose, true),
        Err(error) => environment_ready(purpose, Err(runtime_error(&error))),
    }
}

fn runtime_error(error: &windows::core::Error) -> String {
    tracing::warn!(%error, "WebView2 unavailable for designs");
    "The Microsoft Edge WebView2 Runtime is required to show designs.".into()
}

/// An InPrivate profile per view, as macOS gives each view a fresh
/// non-persistent store: chats' designs share no storage.
fn profile_name() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "halterio-design-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

// ---- page ------------------------------------------------------------------------

struct Page {
    environment: ICoreWebView2Environment,
    composition: ICoreWebView2CompositionController,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    /// The page's root visual and the layer it mounts in, from `generation`.
    visual: Option<(IDCompositionVisual, IDCompositionVisual, u64)>,
    mounted: bool,
    /// What was last handed to WebView2, so an unchanged frame makes no calls.
    applied: Option<Applied>,
    rendering: Option<bool>,
}

#[derive(Clone, Copy, PartialEq)]
struct Applied {
    origin: (f32, f32),
    size: (i32, i32),
    clip: [f32; 4],
    scale: f32,
}

#[derive(Default)]
struct Geometry {
    /// Page bounds and their visible part, in physical pixels.
    origin: (f32, f32),
    size: (i32, i32),
    clip: D2D_RECT_F,
    scale: f32,
}

type Completion = Box<dyn FnOnce(Result<Option<String>, String>)>;
type CdpDone = Box<dyn FnOnce(Result<Value, String>)>;
type SnapshotDone = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

struct SnapshotJob {
    id: u64,
    full_page: bool,
    limits: model::SnapshotLimits,
    done: SnapshotDone,
}

pub(super) struct Host {
    hwnd: HWND,
    chat_id: String,
    policy: ViewPolicy,
    /// A page's appearance, for its profile.
    dark: Cell<Option<bool>>,
    /// The size [`NativeDesign::stage_offscreen`] asked for, kept for a
    /// controller that doesn't exist yet.
    stage: Cell<Option<(f64, f64)>>,
    /// A page script didn't go in: the page must never load without it.
    page_setup_failed: Cell<bool>,
    /// A page: its host asked for a load, which is one document, or a page
    /// could make the app copy it again and again.
    document_wanted: Cell<bool>,
    tx: Sender,
    profile: String,
    page: RefCell<Option<Page>>,
    /// An environment or controller is being created.
    starting: Cell<bool>,
    /// The helper's world is set up: navigation may start.
    ready: Cell<bool>,
    pending_url: RefCell<Option<String>>,
    /// The main frame's DevTools id, and its helper world's context.
    main_frame: RefCell<Option<String>>,
    world: Cell<Option<i64>>,
    presentation: Cell<Presentation>,
    geometry: RefCell<Geometry>,
    has_area: Cell<bool>,
    /// The window's scale, for pages laid out off screen.
    scale: Cell<f32>,
    zoom: Cell<f64>,
    /// A document has finished loading at least once.
    shown: Cell<bool>,
    failed: Cell<bool>,
    /// Laid out off screen for a snapshot ([`NativeDesign::stage_offscreen`]):
    /// rendered, but not mounted.
    staged: Cell<bool>,
    capturing: Cell<u32>,
    /// Scheme requests waiting for an answer.
    tasks: RefCell<
        HashMap<
            u64,
            (
                ICoreWebView2WebResourceRequestedEventArgs,
                ICoreWebView2Deferral,
            ),
        >,
    >,
    next_task: Cell<u64>,
    pending_scroll: Cell<Option<(f64, f64)>>,
    reload_waiting: Cell<Option<u64>>,
    reload_count: Cell<u64>,
    snapshots: RefCell<VecDeque<SnapshotJob>>,
    snapshot_running: Cell<Option<u64>>,
    snapshot_count: Cell<u64>,
    /// Pointer buttons pressed inside the page (forwarded until released).
    pressed: Cell<u32>,
    hovered: Cell<bool>,
}

pub(super) struct NativeDesign(Rc<Host>);

impl NativeDesign {
    pub fn new(
        window: &Window,
        chat_id: &str,
        policy: &ViewPolicy,
        tx: Sender,
    ) -> Result<Self, String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if !model::valid_chat_id(chat_id) {
            return Err("This chat can’t show designs".into());
        }
        let hwnd = match HasWindowHandle::window_handle(window)
            .map_err(|error| error.to_string())?
            .as_raw()
        {
            RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as *mut _),
            _ => return Err("Designs need a Win32 window".into()),
        };
        window
            .enable_scene_overlay()
            .map_err(|error| error.to_string())?;
        let host = Rc::new(Host {
            hwnd,
            chat_id: chat_id.to_string(),
            policy: policy.clone(),
            dark: Cell::new(None),
            stage: Cell::new(None),
            page_setup_failed: Cell::new(false),
            document_wanted: Cell::new(false),
            tx,
            profile: profile_name(),
            page: RefCell::new(None),
            starting: Cell::new(false),
            ready: Cell::new(false),
            pending_url: RefCell::new(None),
            main_frame: RefCell::new(None),
            world: Cell::new(None),
            presentation: Cell::new(Presentation::Hidden),
            geometry: RefCell::new(Geometry::default()),
            has_area: Cell::new(false),
            scale: Cell::new(window.scale_factor()),
            zoom: Cell::new(1.0),
            shown: Cell::new(false),
            failed: Cell::new(false),
            staged: Cell::new(false),
            capturing: Cell::new(0),
            tasks: RefCell::new(HashMap::new()),
            next_task: Cell::new(1),
            pending_scroll: Cell::new(None),
            reload_waiting: Cell::new(None),
            reload_count: Cell::new(0),
            snapshots: RefCell::new(VecDeque::new()),
            snapshot_running: Cell::new(None),
            snapshot_count: Cell::new(0),
            pressed: Cell::new(0),
            hovered: Cell::new(false),
        });
        Host::start(&host);
        Ok(Self(host))
    }

    pub fn handle(&self) -> Rc<Host> {
        self.0.clone()
    }

    pub fn load(&self, url: &str) -> Result<(), String> {
        let host = &self.0;
        host.pending_scroll.set(None);
        host.reload_waiting.set(None);
        host.failed.set(false);
        host.update_visibility();
        host.document_wanted.set(true);
        match host.webview().filter(|_| host.ready.get()) {
            Some(webview) => {
                unsafe { webview.Navigate(&HSTRING::from(url)) }.map_err(|error| error.message())
            }
            None => {
                *host.pending_url.borrow_mut() = Some(url.into());
                if host.page.borrow().is_none() && !host.starting.get() {
                    Host::start(host);
                }
                Ok(())
            }
        }
    }

    /// Reload, coming back to the same scroll position. Returns the
    /// reload's number while it waits for the page to say where it's
    /// scrolled: pass it to [`Self::reload_now`] after a moment, so a page
    /// that doesn't answer (a busy script) still reloads.
    pub fn reload(&self) -> Option<u64> {
        let host = &self.0;
        host.failed.set(false);
        host.update_visibility();
        if !host.shown.get() || host.world.get().is_none() {
            host.reload_waiting.set(None);
            host.reload_page();
            return None;
        }
        let token = host.reload_count.get() + 1;
        host.reload_count.set(token);
        host.reload_waiting.set(Some(token));
        let weak = Rc::downgrade(host);
        host.evaluate(
            "__halterioDesign.metrics()",
            Some(Box::new(move |result| {
                let Some(host) = weak.upgrade() else {
                    return;
                };
                if host.reload_waiting.get() != Some(token) {
                    return; // reloaded without it already
                }
                host.reload_waiting.set(None);
                if let Some(scroll) = result.ok().flatten().and_then(|json| scroll_of(&json)) {
                    host.pending_scroll.set(Some(scroll));
                }
                host.reload_page();
            })),
        );
        Some(token)
    }

    /// Reload `token`'s reload now, without restoring scroll, if the page
    /// still hasn't answered.
    pub fn reload_now(&self, token: u64) {
        let host = &self.0;
        if host.reload_waiting.get() == Some(token) {
            host.reload_waiting.set(None);
            tracing::debug!("design page didn't report its scroll; reloading without it");
            host.reload_page();
        }
    }

    /// The scheme request `id` is still waiting for an answer.
    pub fn wants_asset(&self, id: u64) -> bool {
        self.0.tasks.borrow().contains_key(&id)
    }

    pub fn respond(&self, task: u64, result: Result<(String, Vec<u8>), String>) {
        let Some((args, deferral)) = self.0.tasks.borrow_mut().remove(&task) else {
            return;
        };
        let Some(environment) = self
            .0
            .page
            .borrow()
            .as_ref()
            .map(|page| page.environment.clone())
        else {
            return;
        };
        let policy = &self.0.policy;
        match result {
            Ok((mime, bytes)) => answer(&environment, policy, &args, 200, "OK", &mime, &bytes),
            Err(_) => not_found(&environment, policy, &args),
        }
        unsafe {
            let _ = deferral.Complete();
        }
    }

    /// A page's appearance: `prefers-color-scheme` follows its profile, of
    /// which each view has its own.
    pub fn set_dark(&self, dark: bool) {
        self.0.dark.set(Some(dark));
        self.0.apply_dark();
    }

    /// The app window's scale, for a page that's never placed in it.
    pub fn set_render_scale(&self, scale: f32) {
        self.0.scale.set(scale);
    }

    /// Run `script` in the helper's world; nothing comes back.
    pub fn run_in_world(&self, script: &str) {
        self.0.evaluate(script, None);
    }

    /// End the page now. Whether closing the controller ends a spinning
    /// renderer is unproved (§7); if it doesn't, `BrowserProcessId` and the
    /// environment's process list give its pid. It's why pages stay off here.
    pub fn kill(&self) {
        self.0.close_page();
    }

    pub fn present(&self, presentation: Presentation) {
        let host = &self.0;
        host.presentation.set(presentation);
        if presentation != Presentation::Hidden {
            // On screen, the pane places the page again.
            host.staged.set(false);
        }
        if presentation != Presentation::Live {
            host.leave();
        }
        host.update_visibility();
    }

    pub fn finished(&self) {
        self.0.shown.set(true);
        self.0.update_visibility();
    }

    pub fn failed(&self) {
        self.0.failed.set(true);
        self.0.update_visibility();
    }

    /// After the helper's `loaded`: put the mode back and restore scroll.
    pub fn loaded(&self, mode: model::DesignMode) {
        let host = &self.0;
        if mode != model::DesignMode::Browse {
            host.set_mode(mode);
        }
        if let Some((x, y)) = host.pending_scroll.take() {
            host.evaluate(&format!("__halterioDesign.restoreScroll({x}, {y})"), None);
        }
    }

    pub fn set_mode(&self, mode: model::DesignMode) {
        self.0.set_mode(mode);
    }

    pub fn set_var(&self, name: &str, value: &str) {
        let (Ok(name), Ok(value)) = (serde_json::to_string(name), serde_json::to_string(value))
        else {
            return;
        };
        self.0
            .evaluate(&format!("__halterioDesign.setVar({name}, {value})"), None);
    }

    /// Outline the element `selector` names and hold the outline there
    /// (comment mode's open box); `None` lets it follow the pointer again.
    pub fn highlight(&self, selector: Option<&str>) {
        let argument = selector
            .and_then(|selector| serde_json::to_string(selector).ok())
            .unwrap_or_else(|| "null".into());
        self.0
            .evaluate(&format!("__halterioDesign.highlight({argument})"), None);
    }

    /// Hand the keyboard back to GPUI (a comment box over the page needs it).
    pub fn release_focus(&self) {
        self.0.release_focus();
    }

    /// Lay the page out at `width`×`height` CSS px, unzoomed, while the
    /// view isn't on screen, so it can be rendered for an agent. It renders
    /// without being mounted; the next on-screen sync puts it back.
    pub fn stage_offscreen(&self, width: f64, height: f64) {
        let host = &self.0;
        if host.presentation.get() != Presentation::Hidden {
            return;
        }
        host.staged.set(true);
        host.set_zoom(1.0);
        host.stage.set(Some((width, height)));
        host.apply_stage();
        host.update_visibility();
    }

    /// A PNG of the design: the visible viewport, or (`full_page`) the
    /// document's whole height, up to [`MAX_CAPTURE_HEIGHT`] CSS px. It's
    /// drawn at the page's own scale (CSS px × the window's scale, whatever
    /// the pane's zoom), scaled down to fit `limits`. Snapshots run one at a
    /// time.
    pub fn snapshot(
        &self,
        full_page: bool,
        limits: model::SnapshotLimits,
        done: SnapshotDone,
    ) -> u64 {
        let host = &self.0;
        let id = host.snapshot_count.get() + 1;
        host.snapshot_count.set(id);
        host.snapshots.borrow_mut().push_back(SnapshotJob {
            id,
            full_page,
            limits,
            done,
        });
        if host.snapshot_running.get().is_none() {
            next_snapshot(host.clone());
        }
        id
    }

    /// Give up on snapshot `id` (its caller stopped waiting): drop it if it
    /// hasn't started; if it's running, let the next one go.
    pub fn abandon_snapshot(&self, id: u64) {
        let host = &self.0;
        host.snapshots.borrow_mut().retain(|job| job.id != id);
        if host.snapshot_running.get() != Some(id) {
            return;
        }
        host.snapshot_running.set(None);
        host.capturing.set(host.capturing.get().saturating_sub(1));
        host.update_visibility();
        next_snapshot(host.clone());
    }

    /// A PDF of the whole page: one page as tall as the document, at its
    /// CSS size, in the screen's media (as macOS's `createPDF`).
    pub fn pdf(&self, done: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {
        let host = self.0.clone();
        if !host.shown.get() {
            done(Err("No design has loaded yet.".into()));
            return;
        }
        let done = Rc::new(RefCell::new(Some(done)));
        let fail = {
            let done = done.clone();
            move |error: String| {
                if let Some(done) = done.borrow_mut().take() {
                    done(Err(error));
                }
            }
        };
        let weak = Rc::downgrade(&host);
        host.cdp(
            "Emulation.setEmulatedMedia",
            json!({ "media": "screen" }),
            None,
        );
        host.evaluate(
            METRICS_JS,
            Some(Box::new(move |result| {
                let Some(host) = weak.upgrade() else {
                    fail("The design view closed.".into());
                    return;
                };
                let metrics = result
                    .ok()
                    .flatten()
                    .and_then(|json| serde_json::from_str::<Value>(&json).ok());
                // The layout's width (no scrollbar), so print lays the page
                // out as the screen does and it fits one page.
                let width = metrics
                    .as_ref()
                    .and_then(|m| m["layoutWidth"].as_f64().or(m["width"].as_f64()))
                    .filter(|width| *width >= 1.0)
                    .unwrap_or(1280.0);
                let height = (metrics
                    .as_ref()
                    .and_then(|m| m["docHeight"].as_f64())
                    .unwrap_or(800.0)
                    .ceil()
                    + 1.0)
                    .clamp(1.0, MAX_CAPTURE_HEIGHT);
                let reset = Rc::downgrade(&host);
                let finish = move |result: Result<Vec<u8>, String>| {
                    if let Some(host) = reset.upgrade() {
                        host.cdp("Emulation.setEmulatedMedia", json!({ "media": "" }), None);
                    }
                    if let Some(done) = done.borrow_mut().take() {
                        done(result);
                    }
                };
                print_one_page(&host, width, height, 0, Box::new(finish));
            })),
        );
    }

    #[cfg(feature = "design-fixture")]
    pub fn fixture_eval(&self, script: &str) {
        self.0.evaluate(script, None);
    }

    /// Run `script` in the helper's world and send its string result on as
    /// a helper message, the way the helper's own `pick` arrives.
    #[cfg(feature = "design-fixture")]
    pub fn fixture_message(&self, script: &str, tx: Sender) {
        self.0.evaluate(
            script,
            Some(Box::new(move |result| match result {
                Ok(Some(raw)) => {
                    let _ = tx.send(NativeEvent::Message(raw));
                }
                other => eprintln!("fixture script returned {other:?}"),
            })),
        );
    }
}

/// Start the next queued snapshot, if there is one and none is running.
fn next_snapshot(host: Rc<Host>) {
    if host.snapshot_running.get().is_some() {
        return;
    }
    let Some(job) = host.snapshots.borrow_mut().pop_front() else {
        return;
    };
    host.snapshot_running.set(Some(job.id));
    let SnapshotJob {
        id,
        full_page,
        limits,
        done,
    } = job;
    let weak = Rc::downgrade(&host);
    let done: SnapshotDone = Box::new(move |result| {
        let next = weak.upgrade().filter(|host| {
            let current = host.snapshot_running.get() == Some(id);
            if current {
                host.snapshot_running.set(None);
                host.capturing.set(host.capturing.get().saturating_sub(1));
                host.update_visibility();
            }
            current
        });
        done(result);
        if let Some(host) = next {
            next_snapshot(host);
        }
    });
    capture(&host, full_page, limits, done);
}

type PdfDone = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

/// Print one `width`×`height` CSS px page (`Page.printToPDF`). Print lays
/// the page out a little taller than the screen, so a PDF that spilled onto
/// a second page is printed again, taller; older runtimes use the print API.
fn print_one_page(host: &Rc<Host>, width: f64, height: f64, attempt: u32, done: PdfDone) {
    let inches = |px: f64| px / 96.0;
    let weak = Rc::downgrade(host);
    host.cdp(
        "Page.printToPDF",
        json!({
            "printBackground": true,
            "preferCSSPageSize": false,
            "paperWidth": inches(width),
            "paperHeight": inches(height),
            "marginTop": 0, "marginBottom": 0, "marginLeft": 0, "marginRight": 0,
        }),
        Some(Box::new(move |result| {
            use base64::Engine as _;
            let Some(host) = weak.upgrade() else {
                done(Err("The design view closed.".into()));
                return;
            };
            let pdf = result.ok().and_then(|value| {
                base64::engine::general_purpose::STANDARD
                    .decode(value["data"].as_str()?)
                    .ok()
            });
            match pdf {
                Some(pdf) if pdf.starts_with(b"%PDF") => {
                    let taller = (model::pdf_page_count(&pdf) > 1)
                        .then(|| model::taller_pdf_page(height, attempt))
                        .flatten();
                    match taller {
                        Some(taller) => print_one_page(&host, width, taller, attempt + 1, done),
                        None => done(Ok(pdf)),
                    }
                }
                _ => {
                    let done = Rc::new(RefCell::new(Some(done)));
                    let finish = {
                        let done = done.clone();
                        move |result: Result<Vec<u8>, String>| {
                            if let Some(done) = done.borrow_mut().take() {
                                done(result);
                            }
                        }
                    };
                    if let Err(error) = host.print_pdf(width, height, Box::new(finish.clone())) {
                        finish(Err(error));
                    }
                }
            }
        })),
    );
}

/// One snapshot (see [`NativeDesign::snapshot`]), over the DevTools
/// protocol's `Page.captureScreenshot`, which draws beyond the viewport for
/// a full page without resizing the view.
fn capture(host: &Rc<Host>, full_page: bool, limits: model::SnapshotLimits, done: SnapshotDone) {
    // A picture of a page never shows more, so a longer one isn't scaled
    // down to fit what's cut off anyway.
    let tallest = match host.policy {
        ViewPolicy::Design => MAX_CAPTURE_HEIGHT,
        ViewPolicy::Page { .. } => f64::from(model::PAGE_MAX_HEIGHT),
    };
    if !host.shown.get() {
        done(Err("No design has loaded yet.".into()));
        return;
    }
    // Hidden pages don't render; this one does while it's captured.
    host.capturing.set(host.capturing.get() + 1);
    host.update_visibility();
    let done = Rc::new(RefCell::new(Some(done)));
    let finish = {
        let done = done.clone();
        move |result: Result<Vec<u8>, String>| {
            if let Some(done) = done.borrow_mut().take() {
                done(result);
            }
        }
    };
    let weak = Rc::downgrade(host);
    host.evaluate(
        METRICS_JS,
        Some(Box::new(move |result| {
            let Some(host) = weak.upgrade() else {
                finish(Err("The design view closed.".into()));
                return;
            };
            let Some(metrics) = result
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<Value>(&json).ok())
            else {
                finish(Err("The design didn’t answer.".into()));
                return;
            };
            let number = |key: &str| metrics[key].as_f64().filter(|n| n.is_finite());
            let (Some(width), Some(height)) = (number("width"), number("height")) else {
                finish(Err("The design has no size yet.".into()));
                return;
            };
            if width < 1.0 || height < 1.0 {
                finish(Err("The design has no size yet.".into()));
                return;
            }
            let (x, y, height) = if full_page {
                let document = number("docHeight").unwrap_or(height);
                (0.0, 0.0, document.max(height).min(tallest.max(height)))
            } else {
                (
                    number("x").unwrap_or(0.0),
                    number("y").unwrap_or(0.0),
                    height,
                )
            };
            let backing = f64::from(host.scale.get()).clamp(0.5, 4.0);
            let fit = limits.fit(width * backing, height * backing);
            host.cdp(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "fromSurface": true,
                    "captureBeyondViewport": full_page,
                    "clip": { "x": x, "y": y, "width": width, "height": height, "scale": fit },
                }),
                Some(Box::new(move |result| {
                    finish(result.and_then(|value| {
                        use base64::Engine as _;
                        let data = value["data"].as_str().ok_or("The snapshot was empty.")?;
                        base64::engine::general_purpose::STANDARD
                            .decode(data)
                            .map_err(|_| "The snapshot couldn’t be read.".to_string())
                    }))
                })),
            );
        })),
    );
}

fn scroll_of(json: &str) -> Option<(f64, f64)> {
    let value: Value = serde_json::from_str(json).ok()?;
    Some((value["scrollX"].as_f64()?, value["scrollY"].as_f64()?))
}

fn answer(
    environment: &ICoreWebView2Environment,
    policy: &ViewPolicy,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    status: i32,
    reason: &str,
    mime: &str,
    body: &[u8],
) {
    let mut headers = format!("Content-Type: {mime}\r\nCache-Control: no-store");
    // Documents may only connect back to the chat's designs (§3).
    if status == 200
        && let Some(csp) = policy.csp_for(mime)
    {
        headers.push_str("\r\nContent-Security-Policy: ");
        headers.push_str(csp);
    }
    unsafe {
        let stream = SHCreateMemStream(Some(body));
        match environment.CreateWebResourceResponse(
            stream.as_ref(),
            status,
            &HSTRING::from(reason),
            &HSTRING::from(headers),
        ) {
            Ok(response) => {
                let _ = args.SetResponse(&response);
            }
            Err(error) => tracing::warn!(%error, "design response not created"),
        }
    }
}

fn not_found(
    environment: &ICoreWebView2Environment,
    policy: &ViewPolicy,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) {
    answer(
        environment,
        policy,
        args,
        404,
        "Not Found",
        "text/plain; charset=utf-8",
        b"Not found",
    );
}

fn read_stream(stream: &IStream) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    unsafe {
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(|error| error.message())?;
        loop {
            let mut read = 0u32;
            let result = stream.Read(
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                Some(&mut read),
            );
            if result.is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&buffer[..read as usize]);
        }
    }
    Ok(out)
}

impl Host {
    fn webview(&self) -> Option<ICoreWebView2> {
        self.page.borrow().as_ref().map(|page| page.webview.clone())
    }

    /// Create the page in the design environment.
    fn start(host: &Rc<Self>) {
        host.starting.set(true);
        let weak = Rc::downgrade(host);
        with_environment(
            Purpose::of(&host.policy),
            Box::new(move |environment| {
                let Some(host) = weak.upgrade() else { return };
                match environment {
                    Ok(environment) => {
                        if let Err(error) = Host::create_controller(&host, &environment) {
                            host.fail(&runtime_error(&error));
                        }
                    }
                    Err(error) => host.fail(&error),
                }
            }),
        );
    }

    fn create_controller(
        host: &Rc<Self>,
        environment: &ICoreWebView2Environment,
    ) -> windows::core::Result<()> {
        let attach_environment = environment.clone();
        let weak = Rc::downgrade(host);
        let handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
            move |result, composition| {
                let Some(host) = weak.upgrade() else {
                    return Ok(());
                };
                match result.and_then(|()| composition.ok_or_else(windows::core::Error::empty)) {
                    Ok(composition) => {
                        if let Err(error) = Host::attach(&host, composition, &attach_environment) {
                            host.fail(&runtime_error(&error));
                        }
                    }
                    Err(error) => host.fail(&runtime_error(&error)),
                }
                Ok(())
            },
        ));
        // InPrivate in the view's own profile, or not at all.
        unsafe {
            let environment = environment.cast::<ICoreWebView2Environment10>()?;
            let options = environment.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(true)?;
            options.SetProfileName(&HSTRING::from(host.profile.as_str()))?;
            environment
                .CreateCoreWebView2CompositionControllerWithOptions(host.hwnd, &options, &handler)
        }
    }

    fn attach(
        host: &Rc<Self>,
        composition: ICoreWebView2CompositionController,
        environment: &ICoreWebView2Environment,
    ) -> windows::core::Result<()> {
        let controller: ICoreWebView2Controller = composition.cast()?;
        let webview = unsafe { controller.CoreWebView2()? };
        let chat = host.chat_id.clone();
        let policy = host.policy.clone();
        let page = matches!(policy, ViewPolicy::Page { .. });
        unsafe {
            let settings = webview.Settings()?;
            settings.SetAreDevToolsEnabled(cfg!(debug_assertions))?;
            // No page↔host channel besides the helper's binding.
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                // Ctrl+R, Ctrl+P, F5 and the like are the app's, not the page's.
                settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
                settings.SetIsPasswordAutosaveEnabled(false)?;
                settings.SetIsGeneralAutofillEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings5>() {
                settings.SetIsPinchZoomEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
                settings.SetIsSwipeNavigationEnabled(false)?;
            }
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller3>() {
                // GPUI owns DPI: it re-syncs the scale with the bounds.
                controller.SetShouldDetectMonitorScaleChanges(false)?;
            }
            controller.SetIsVisible(false)?;
            let mut token = 0i64;
            if page {
                // A file dropped on a page would reach its scripts.
                controller
                    .cast::<ICoreWebView2Controller4>()?
                    .SetAllowExternalDrop(false)?;
                // A second layer under the arguments: anything else a page
                // asks for gets a 403.
                webview.AddWebResourceRequestedFilter(
                    &HSTRING::from("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                )?;
            }

            // The scheme, from every frame: only the chat's files under
            // designs/; the rest 404 without asking the engine.
            let filter = HSTRING::from(format!("{}://*", model::SCHEME));
            match webview.cast::<ICoreWebView2_22>() {
                Ok(webview22) => webview22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &filter,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?,
                Err(_) => webview.AddWebResourceRequestedFilter(
                    &filter,
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                )?,
            }
            let weak = Rc::downgrade(host);
            let resources_environment = environment.clone();
            let resources_policy = policy.clone();
            webview.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut uri = PWSTR::null();
                    args.Request()?.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    if page && !uri.starts_with(&format!("{}:", model::SCHEME)) {
                        // `data:` and `blob:` are the page's own.
                        if !(uri.starts_with("data:") || uri.starts_with("blob:")) {
                            answer(
                                &resources_environment,
                                &resources_policy,
                                &args,
                                403,
                                "Forbidden",
                                "text/plain; charset=utf-8",
                                b"Forbidden",
                            );
                        }
                        return Ok(());
                    }
                    let Some(path) = model::parse_design_url(&uri, &host.chat_id)
                        .ok()
                        .filter(|path| model::is_servable_path(path))
                        .filter(|_| !page || host.document_wanted.replace(false))
                    else {
                        not_found(&resources_environment, &resources_policy, &args);
                        return Ok(());
                    };
                    let deferral = args.GetDeferral()?;
                    let id = host.next_task.get();
                    host.next_task.set(id + 1);
                    host.tasks
                        .borrow_mut()
                        .insert(id, (args.clone(), deferral.clone()));
                    if host.tx.send(NativeEvent::Asset { task: id, path }).is_err() {
                        host.tasks.borrow_mut().remove(&id);
                        not_found(&resources_environment, &resources_policy, &args);
                        deferral.Complete()?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            // Top-level navigation stays within the chat's designs.
            let weak = Rc::downgrade(host);
            let policy_chat = chat.clone();
            let navigation_policy = policy.clone();
            webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut uri = PWSTR::null();
                    let mut user = windows::core::BOOL::default();
                    // Fail closed: an unreadable target is cancelled.
                    let read = args.Uri(&mut uri).map(|()| take_pwstr(uri));
                    let _ = args.IsUserInitiated(&mut user);
                    let decision = match read {
                        Ok(uri) => {
                            navigation_policy.navigation(&uri, &policy_chat, true, user.as_bool())
                        }
                        Err(_) => NavDecision::Cancel,
                    };
                    match decision {
                        NavDecision::Allow => {
                            host.world.set(None);
                            let _ = host.tx.send(NativeEvent::Started);
                        }
                        NavDecision::OpenExternal(url) => {
                            args.SetCancel(true)?;
                            let _ = host.tx.send(NativeEvent::OpenExternal(url));
                        }
                        NavDecision::Cancel => {
                            tracing::debug!("design navigation refused");
                            args.SetCancel(true)?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // Frames may also embed https and about: documents.
            let frame_chat = chat.clone();
            let frame_policy = policy.clone();
            webview.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut uri = PWSTR::null();
                        let allowed = args.Uri(&mut uri).is_ok_and(|()| {
                            frame_policy.navigation(&take_pwstr(uri), &frame_chat, false, false)
                                == NavDecision::Allow
                        });
                        if !allowed {
                            args.SetCancel(true)?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // New windows never open; a clicked http(s) link goes to the
            // system browser.
            let weak = Rc::downgrade(host);
            let window_chat = chat.clone();
            let window_policy = policy.clone();
            webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    args.SetHandled(true)?;
                    let mut user = windows::core::BOOL::default();
                    args.IsUserInitiated(&mut user)?;
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    if let NavDecision::OpenExternal(url) = window_policy.navigation(
                        &take_pwstr(uri),
                        &window_chat,
                        true,
                        user.as_bool(),
                    ) {
                        let _ = host.tx.send(NativeEvent::OpenExternal(url));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // The document actually loaded (a clicked link between designs
            // included); `history.pushState` doesn't come through here.
            let weak = Rc::downgrade(host);
            webview.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |sender, _| {
                    let (Some(host), Some(sender)) = (weak.upgrade(), sender) else {
                        return Ok(());
                    };
                    let mut source = PWSTR::null();
                    sender.Source(&mut source)?;
                    // A new document may come with the default zoom.
                    host.reapply_zoom();
                    let _ = host.tx.send(NativeEvent::Committed(take_pwstr(source)));
                    Ok(())
                })),
                &mut token,
            )?;
            let weak = Rc::downgrade(host);
            webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut success = windows::core::BOOL::default();
                    args.IsSuccess(&mut success)?;
                    if success.as_bool() {
                        let _ = host.tx.send(NativeEvent::Finished);
                        return Ok(());
                    }
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    args.WebErrorStatus(&mut status)?;
                    // A newer load replaced it, or the policy refused it.
                    if status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED {
                        return Ok(());
                    }
                    tracing::warn!(status = status.0, "design load failed");
                    let _ = host.tx.send(NativeEvent::Failed(
                        "This design couldn’t be loaded. Check that the file exists, then reload."
                            .into(),
                    ));
                    Ok(())
                })),
                &mut token,
            )?;
            let weak = Rc::downgrade(host);
            webview.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ProcessFailedKind(&mut kind)?;
                    match kind {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            host.browser_exited();
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                        | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                            let _ = host.tx.send(NativeEvent::Crashed);
                            let _ = host.tx.send(NativeEvent::Failed(
                                "The design stopped responding. Reload to continue.".into(),
                            ));
                        }
                        kind => tracing::debug!(kind = kind.0, "design helper process failed"),
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // No other apps (halterio://, ms-*, mailto:), downloads or
            // permissions from a design.
            if let Ok(webview18) = webview.cast::<ICoreWebView2_18>() {
                webview18.add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(webview4) = webview.cast::<ICoreWebView2_4>() {
                webview4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(|_, args| {
                        if let Some(args) = args {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let weak = Rc::downgrade(host);
            composition.add_CursorChanged(
                &CursorChangedEventHandler::create(Box::new(move |sender, _| {
                    if let (Some(host), Some(sender)) = (weak.upgrade(), sender) {
                        let mut id = 0u32;
                        sender.SystemCursorId(&mut id)?;
                        let _ = host.tx.send(NativeEvent::Cursor(cursor_style(id)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let weak = Rc::downgrade(host);
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let (Some(host), Some(args)) = (weak.upgrade(), args) else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    args.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut key = 0u32;
                    args.VirtualKey(&mut key)?;
                    if let Some(keystroke) = accelerator(key).filter(app_shortcut)
                        && host.tx.send(NativeEvent::Key(keystroke)).is_ok()
                    {
                        args.SetHandled(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            Host::on_protocol_event(
                host,
                &webview,
                "Runtime.executionContextCreated",
                |host, value| {
                    let context = &value["context"];
                    let main = host.main_frame.borrow();
                    if context["name"].as_str() == Some(model::WORLD_NAME)
                        && main.is_some()
                        && context["auxData"]["frameId"].as_str() == main.as_deref()
                    {
                        host.world.set(context["id"].as_i64());
                    }
                },
            )?;
            Host::on_protocol_event(
                host,
                &webview,
                "Runtime.executionContextDestroyed",
                |host, value| {
                    if value["executionContextId"].as_i64() == host.world.get() {
                        host.world.set(None);
                    }
                },
            )?;
            Host::on_protocol_event(
                host,
                &webview,
                "Runtime.executionContextsCleared",
                |host, _| {
                    host.world.set(None);
                },
            )?;
            Host::on_protocol_event(host, &webview, "Runtime.bindingCalled", |host, value| {
                // Only from the helper's world in the main frame.
                if value["name"].as_str() != Some(model::BINDING_NAME)
                    || host.world.get().is_none()
                    || value["executionContextId"].as_i64() != host.world.get()
                {
                    return;
                }
                if let Some(payload) = value["payload"].as_str()
                    && payload.len() <= model::MAX_MESSAGE_BYTES
                {
                    let _ = host.tx.send(NativeEvent::Message(payload.to_string()));
                }
            })?;
        }
        *host.page.borrow_mut() = Some(Page {
            environment: environment.clone(),
            composition,
            controller,
            webview,
            visual: None,
            mounted: false,
            applied: None,
            rendering: None,
        });
        host.starting.set(false);
        host.apply_dark();
        host.apply_stage();
        host.apply_geometry();
        host.update_visibility();
        Host::set_up_world(host);
        Ok(())
    }

    /// The helper's isolated world and its binding, then the first load.
    fn set_up_world(host: &Rc<Self>) {
        let logged = |method: &'static str| -> Option<CdpDone> {
            Some(Box::new(move |result| {
                if let Err(error) = result {
                    tracing::warn!(method, %error, "design view setup failed");
                }
            }))
        };
        host.cdp("Page.enable", json!({}), logged("Page.enable"));
        host.cdp("Runtime.enable", json!({}), logged("Runtime.enable"));
        let weak = Rc::downgrade(host);
        host.cdp(
            "Page.getFrameTree",
            json!({}),
            Some(Box::new(move |result| {
                if let (Some(host), Ok(tree)) = (weak.upgrade(), result) {
                    *host.main_frame.borrow_mut() =
                        tree["frameTree"]["frame"]["id"].as_str().map(str::to_owned);
                }
            })),
        );
        host.cdp(
            "Runtime.addBinding",
            json!({ "name": model::BINDING_NAME, "executionContextName": model::WORLD_NAME }),
            logged("Runtime.addBinding"),
        );
        if let ViewPolicy::Page { world_script, .. } = &host.policy {
            let required = || -> Option<CdpDone> {
                let weak = Rc::downgrade(host);
                Some(Box::new(move |result| {
                    if let Err(error) = result {
                        tracing::warn!(%error, "a page's script not installed");
                        if let Some(host) = weak.upgrade() {
                            host.page_setup_failed.set(true);
                            host.fail("The design view couldn’t start.");
                        }
                    }
                }))
            };
            // Ahead of every script of the page, in every frame: a second
            // layer under the arguments. The page doesn't load without it.
            host.cdp(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": model::PAGE_WORLD_SCRIPT }),
                required(),
            );
            host.cdp(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": &**world_script, "worldName": model::WORLD_NAME }),
                required(),
            );
        }
        // The helper first, so its relay listener exists before the relay.
        host.cdp(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": BRIDGE_JS, "worldName": model::WORLD_NAME }),
            logged("Page.addScriptToEvaluateOnNewDocument"),
        );
        let weak = Rc::downgrade(host);
        host.cdp(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": RELAY_JS }),
            Some(Box::new(move |result| {
                let Some(host) = weak.upgrade() else { return };
                if let Err(error) = result {
                    tracing::warn!(%error, "design helper not installed");
                    host.fail("The design view couldn’t start.");
                    return;
                }
                if host.page_setup_failed.get() {
                    return;
                }
                host.ready.set(true);
                if let Some(url) = host.pending_url.borrow_mut().take()
                    && let Some(webview) = host.webview()
                {
                    unsafe {
                        let _ = webview.Navigate(&HSTRING::from(url));
                    }
                }
            })),
        );
    }

    fn on_protocol_event(
        host: &Rc<Self>,
        webview: &ICoreWebView2,
        event: &str,
        handle: impl Fn(&Rc<Host>, Value) + 'static,
    ) -> windows::core::Result<()> {
        let weak = Rc::downgrade(host);
        let mut token = 0i64;
        unsafe {
            webview
                .GetDevToolsProtocolEventReceiver(&HSTRING::from(event))?
                .add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                        if let (Some(host), Some(args)) = (weak.upgrade(), args) {
                            let mut json = PWSTR::null();
                            args.ParameterObjectAsJson(&mut json)?;
                            if let Ok(value) = serde_json::from_str(&take_pwstr(json)) {
                                handle(&host, value);
                            }
                        }
                        Ok(())
                    })),
                    &mut token,
                )
        }
    }

    /// Call a DevTools protocol method; `done` gets its result object.
    fn cdp(&self, method: &str, params: Value, done: Option<CdpDone>) {
        let done = Rc::new(RefCell::new(done));
        let finish = {
            let done = done.clone();
            move |result: Result<Value, String>| {
                if let Some(done) = done.borrow_mut().take() {
                    done(result);
                }
            }
        };
        let Some(webview) = self.webview() else {
            finish(Err("The design view isn’t ready.".into()));
            return;
        };
        let reply = finish.clone();
        let handler =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
                reply(match result {
                    Ok(()) => serde_json::from_str(&json).map_err(|error| error.to_string()),
                    Err(error) => Err(if json.is_empty() {
                        error.message()
                    } else {
                        json
                    }),
                });
                Ok(())
            }));
        let called = unsafe {
            webview.CallDevToolsProtocolMethod(
                &HSTRING::from(method),
                &HSTRING::from(params.to_string()),
                &handler,
            )
        };
        if let Err(error) = called {
            finish(Err(error.message()));
        }
    }

    /// Run `script` in the helper's world; string results only.
    fn evaluate(&self, script: &str, completion: Option<Completion>) {
        let Some(context) = self.world.get() else {
            if let Some(completion) = completion {
                completion(Err("The design’s helper isn’t running.".into()));
            }
            return;
        };
        self.cdp(
            "Runtime.evaluate",
            json!({ "expression": script, "contextId": context, "returnByValue": true }),
            completion.map(|completion| -> CdpDone {
                Box::new(move |result| {
                    completion(result.and_then(|value| {
                        if let Some(exception) = value.get("exceptionDetails") {
                            return Err(exception["text"]
                                .as_str()
                                .unwrap_or("The script failed.")
                                .to_string());
                        }
                        Ok(value["result"]["value"].as_str().map(str::to_owned))
                    }))
                })
            }),
        );
    }

    fn set_mode(&self, mode: model::DesignMode) {
        self.evaluate(
            &format!("__halterioDesign.setMode(\"{}\")", mode.as_js()),
            None,
        );
    }

    fn reload_page(&self) {
        self.document_wanted.set(true);
        if let Some(webview) = self.webview().filter(|_| self.ready.get()) {
            unsafe {
                let _ = webview.Reload();
            }
        }
    }

    fn print_pdf(
        &self,
        width: f64,
        height: f64,
        done: Box<dyn FnOnce(Result<Vec<u8>, String>)>,
    ) -> Result<(), String> {
        let page = self.page.borrow();
        let page = page.as_ref().ok_or("The design view isn’t ready.")?;
        unsafe {
            let environment = page
                .environment
                .cast::<ICoreWebView2Environment6>()
                .map_err(|_| "PDF export needs a newer WebView2 Runtime.")?;
            let webview = page
                .webview
                .cast::<ICoreWebView2_16>()
                .map_err(|_| "PDF export needs a newer WebView2 Runtime.")?;
            let settings = environment
                .CreatePrintSettings()
                .map_err(|error| error.message())?;
            let inches = |px: f64| px / 96.0;
            let configured = (|| -> windows::core::Result<()> {
                settings.SetOrientation(COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT)?;
                settings.SetPageWidth(inches(width))?;
                settings.SetPageHeight(inches(height))?;
                settings.SetMarginTop(0.0)?;
                settings.SetMarginBottom(0.0)?;
                settings.SetMarginLeft(0.0)?;
                settings.SetMarginRight(0.0)?;
                settings.SetScaleFactor(1.0)?;
                settings.SetShouldPrintBackgrounds(true)?;
                settings.SetShouldPrintHeaderAndFooter(false)?;
                Ok(())
            })();
            configured.map_err(|error| error.message())?;
            let done = RefCell::new(Some(done));
            let handler =
                PrintToPdfStreamCompletedHandler::create(Box::new(move |result, stream| {
                    if let Some(done) = done.borrow_mut().take() {
                        done(
                            result
                                .map_err(|error| error.message())
                                .and_then(|()| {
                                    stream.ok_or_else(|| "The PDF was empty.".to_string())
                                })
                                .and_then(|stream| read_stream(&stream))
                                .and_then(|pdf| {
                                    if pdf.starts_with(b"%PDF") {
                                        Ok(pdf)
                                    } else {
                                        Err("The PDF couldn’t be made.".into())
                                    }
                                }),
                        );
                    }
                    Ok(())
                }));
            webview
                .PrintToPdfStream(&settings, &handler)
                .map_err(|error| error.message())
        }
    }

    fn fail(&self, message: &str) {
        self.starting.set(false);
        let _ = self.tx.send(NativeEvent::Failed(message.into()));
    }

    /// The browser process exited: release the dead page and its
    /// environment; the next load starts both again.
    fn browser_exited(&self) {
        if let Some(page) = self.close_page() {
            forget_environment(&page.environment);
        }
        self.ready.set(false);
        self.fail("The design view stopped. Reload to continue.");
    }

    fn close_page(&self) -> Option<Page> {
        self.tasks.borrow_mut().clear();
        self.world.set(None);
        let page = self.page.borrow_mut().take()?;
        unsafe {
            if let Some((visual, layer, _)) = &page.visual
                && page.mounted
            {
                let _ = layer.RemoveVisual(visual);
            }
            let _ = page.controller.Close();
        }
        Some(page)
    }

    /// Lay the page out at the size asked for, once there's a controller.
    fn apply_stage(&self) {
        let Some((width, height)) = self.stage.get().filter(|_| self.staged.get()) else {
            return;
        };
        let scale = self.scale.get().max(0.5);
        if let Some(page) = self.page.borrow_mut().as_mut() {
            // The next on-screen sync applies its own geometry again.
            page.applied = None;
            unsafe {
                let _ = page.controller.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: (width.max(1.0) * f64::from(scale)).round() as i32,
                    bottom: (height.max(1.0) * f64::from(scale)).round() as i32,
                });
                if let Ok(controller) = page.controller.cast::<ICoreWebView2Controller3>() {
                    let _ = controller.SetRasterizationScale(f64::from(scale));
                }
            }
        }
    }

    fn apply_dark(&self) {
        let (Some(dark), Some(webview)) = (self.dark.get(), self.webview()) else {
            return;
        };
        let scheme = if dark {
            COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
        } else {
            COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
        };
        unsafe {
            if let Ok(webview) = webview.cast::<ICoreWebView2_13>()
                && let Ok(profile) = webview.Profile()
            {
                let _ = profile.SetPreferredColorScheme(scheme);
            }
        }
    }

    fn set_zoom(&self, zoom: f64) {
        let zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
        if (self.zoom.get() - zoom).abs() > 1e-6 {
            self.zoom.set(zoom);
            self.reapply_zoom();
        }
    }

    fn reapply_zoom(&self) {
        if let Some(page) = &*self.page.borrow() {
            unsafe {
                let _ = page.controller.SetZoomFactor(self.zoom.get());
            }
        }
    }

    fn release_focus(&self) {
        unsafe {
            let focus = GetFocus();
            if !focus.is_invalid() && focus != self.hwnd && IsChild(self.hwnd, focus).as_bool() {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
    }

    /// Mount, position and clip the page for a painted frame: `web` is
    /// where the page shows (window points), `mask` GPUI's paint mask,
    /// `zoom` the page zoom that makes the layout width the preset's.
    pub fn sync(
        &self,
        web: Bounds<Pixels>,
        mask: Bounds<Pixels>,
        scale: f32,
        composition: Option<gpui::NativeComposition>,
        zoom: f64,
    ) {
        let visible = web.intersect(&mask);
        self.scale.set(scale);
        {
            let mut geometry = self.geometry.borrow_mut();
            let x = f32::from(web.origin.x) * scale;
            let y = f32::from(web.origin.y) * scale;
            geometry.origin = (x.round(), y.round());
            geometry.size = (
                (f32::from(web.size.width) * scale).round().max(0.) as i32,
                (f32::from(web.size.height) * scale).round().max(0.) as i32,
            );
            geometry.clip = D2D_RECT_F {
                left: (f32::from(visible.origin.x) * scale - x).max(0.),
                top: (f32::from(visible.origin.y) * scale - y).max(0.),
                right: (f32::from(visible.origin.x + visible.size.width) * scale - x).max(0.),
                bottom: (f32::from(visible.origin.y + visible.size.height) * scale - y).max(0.),
            };
            geometry.scale = scale;
        }
        self.has_area
            .set(f32::from(visible.size.width) > 0. && f32::from(visible.size.height) > 0.);
        if let Some(composition) = composition {
            self.remount(composition);
        }
        self.set_zoom(zoom);
        self.apply_geometry();
        self.update_visibility();
    }

    /// (Re)create the page visual when the renderer's device generation
    /// changes (first frame, or GPU recovery).
    fn remount(&self, composition: gpui::NativeComposition) {
        let mut page = self.page.borrow_mut();
        let Some(page) = page.as_mut() else { return };
        if page
            .visual
            .as_ref()
            .is_some_and(|(_, _, generation)| *generation >= composition.generation)
        {
            return;
        }
        let mounted = unsafe {
            let (Some(device), Some(layer)) = (
                IDCompositionDevice::from_raw_borrowed(&composition.device),
                IDCompositionVisual::from_raw_borrowed(&composition.layer),
            ) else {
                return;
            };
            device.CreateVisual().and_then(|visual| {
                page.composition.SetRootVisualTarget(&visual)?;
                Ok((visual, layer.clone()))
            })
        };
        match mounted {
            Ok((visual, layer)) => {
                page.visual = Some((visual, layer, composition.generation));
                page.mounted = false;
                page.applied = None;
            }
            Err(error) => tracing::warn!(%error, "design visual unavailable"),
        }
    }

    fn apply_geometry(&self) {
        if self.staged.get() {
            return;
        }
        let mut page = self.page.borrow_mut();
        let Some(page) = page.as_mut() else { return };
        let geometry = self.geometry.borrow();
        let next = Applied {
            origin: geometry.origin,
            size: geometry.size,
            clip: [
                geometry.clip.left,
                geometry.clip.top,
                geometry.clip.right,
                geometry.clip.bottom,
            ],
            scale: geometry.scale,
        };
        let previous = page.applied.replace(next);
        if previous == Some(next) {
            return;
        }
        unsafe {
            if let Some((visual, _, _)) = &page.visual {
                if previous.is_none_or(|p| p.origin != next.origin) {
                    let _ = visual.SetOffsetX2(next.origin.0);
                    let _ = visual.SetOffsetY2(next.origin.1);
                }
                if previous.is_none_or(|p| p.clip != next.clip) {
                    let _ = visual.SetClip2(&geometry.clip);
                }
            }
            if previous.is_none_or(|p| p.size != next.size) {
                let _ = page.controller.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: next.size.0,
                    bottom: next.size.1,
                });
            }
            if next.scale > 0.
                && previous.is_none_or(|p| p.scale != next.scale)
                && let Ok(controller) = page.controller.cast::<ICoreWebView2Controller3>()
            {
                let _ = controller.SetRasterizationScale(f64::from(next.scale));
            }
        }
    }

    /// A page on screen renders and mounts; one laid out off screen or
    /// being captured renders without mounting; the rest are throttled
    /// like a background tab.
    fn update_visibility(&self) {
        let visible = self.presentation.get() != Presentation::Hidden
            && self.shown.get()
            && !self.failed.get()
            && self.has_area.get();
        let render = visible || self.staged.get() || self.capturing.get() > 0;
        if !visible || self.presentation.get() == Presentation::Passthrough {
            self.release_focus();
        }
        let mut page = self.page.borrow_mut();
        let Some(page) = page.as_mut() else { return };
        unsafe {
            if page.rendering.replace(render) != Some(render) {
                let _ = page.controller.SetIsVisible(render);
            }
            if let Some((visual, layer, _)) = &page.visual
                && page.mounted != visible
            {
                let _ = if visible {
                    layer.AddVisual(visual, true, None::<&IDCompositionVisual>)
                } else {
                    layer.RemoveVisual(visual)
                };
                page.mounted = visible;
            }
        }
        if !visible {
            self.pressed.set(0);
        }
    }

    fn local_point(&self, position: Point<Pixels>) -> POINT {
        let geometry = self.geometry.borrow();
        POINT {
            x: (f32::from(position.x) * geometry.scale - geometry.origin.0).round() as i32,
            y: (f32::from(position.y) * geometry.scale - geometry.origin.1).round() as i32,
        }
    }

    /// Whether `position` (window points) is on the visible page.
    fn contains(&self, position: Point<Pixels>) -> bool {
        let geometry = self.geometry.borrow();
        let point = self.local_point(position);
        let (x, y) = (point.x as f32, point.y as f32);
        self.page.borrow().as_ref().is_some_and(|page| page.mounted)
            && x >= geometry.clip.left
            && x < geometry.clip.right
            && y >= geometry.clip.top
            && y < geometry.clip.bottom
    }

    /// A press, release or move at `position` (window coordinates).
    /// Presses only count on the page; returns whether this one did.
    pub fn pointer(
        &self,
        kind: PointerKind,
        position: Point<Pixels>,
        button: Option<MouseButton>,
        modifiers: Modifiers,
        click_count: usize,
    ) -> bool {
        if kind == PointerKind::Down && !self.contains(position) {
            return false;
        }
        if kind == PointerKind::Move && !self.contains(position) && self.pressed.get() == 0 {
            self.leave();
            return false;
        }
        let page = self.page.borrow();
        let Some(page) = page.as_ref() else {
            return false;
        };
        let bit = match button {
            Some(MouseButton::Left) => 1,
            Some(MouseButton::Right) => 2,
            Some(MouseButton::Middle) => 4,
            _ => 0,
        };
        let pressed = match kind {
            PointerKind::Down => self.pressed.get() | bit,
            PointerKind::Up => self.pressed.get() & !bit,
            PointerKind::Move => self.pressed.get(),
        };
        let event = match (kind, button) {
            (PointerKind::Move, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
            (PointerKind::Down, Some(MouseButton::Left)) if click_count.is_multiple_of(2) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK
            }
            (PointerKind::Down, Some(MouseButton::Left)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN
            }
            (PointerKind::Up, Some(MouseButton::Left)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP
            }
            (PointerKind::Down, Some(MouseButton::Right)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN
            }
            (PointerKind::Up, Some(MouseButton::Right)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP
            }
            (PointerKind::Down, Some(MouseButton::Middle)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN
            }
            (PointerKind::Up, Some(MouseButton::Middle)) => {
                COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP
            }
            _ => return false,
        };
        self.pressed.set(pressed);
        self.hovered.set(true);
        unsafe {
            let _ = page.composition.SendMouseInput(
                event,
                virtual_keys(pressed, modifiers),
                0,
                self.local_point(position),
            );
            if kind == PointerKind::Down {
                let _ = page
                    .controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
        true
    }

    /// GPUI line deltas use WHEEL_DELTA per three lines; precise (pixel)
    /// deltas map 100 px to one notch, matching Chromium's own scaling.
    pub fn wheel(
        &self,
        position: Point<Pixels>,
        delta: gpui::ScrollDelta,
        modifiers: Modifiers,
    ) -> bool {
        if !self.contains(position) {
            return false;
        }
        let page = self.page.borrow();
        let Some(page) = page.as_ref() else {
            return false;
        };
        const WHEEL_DELTA: f32 = 120.;
        let delta = match delta {
            gpui::ScrollDelta::Lines(lines) => {
                gpui::point(lines.x * WHEEL_DELTA / 3., lines.y * WHEEL_DELTA / 3.)
            }
            gpui::ScrollDelta::Pixels(pixels) => gpui::point(
                f32::from(pixels.x) * WHEEL_DELTA / 100.,
                f32::from(pixels.y) * WHEEL_DELTA / 100.,
            ),
        };
        let point = self.local_point(position);
        let keys = virtual_keys(self.pressed.get(), modifiers);
        unsafe {
            if delta.y != 0. {
                let _ = page.composition.SendMouseInput(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
                    keys,
                    (delta.y.round() as i32) as u32,
                    point,
                );
            }
            if delta.x != 0. {
                let _ = page.composition.SendMouseInput(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL,
                    keys,
                    (-(delta.x.round()) as i32) as u32,
                    point,
                );
            }
        }
        true
    }

    pub fn leave(&self) {
        if !self.hovered.replace(false) {
            return;
        }
        if let Some(page) = &*self.page.borrow() {
            unsafe {
                let _ = page.composition.SendMouseInput(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    0,
                    POINT::default(),
                );
            }
        }
    }

    pub fn pressed(&self) -> bool {
        self.pressed.get() != 0
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.release_focus();
        self.close_page();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PointerKind {
    Down,
    Up,
    Move,
}

fn virtual_keys(pressed: u32, modifiers: Modifiers) -> COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS {
    let mut keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE.0;
    if pressed & 1 != 0 {
        keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON.0;
    }
    if pressed & 2 != 0 {
        keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON.0;
    }
    if pressed & 4 != 0 {
        keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON.0;
    }
    if modifiers.shift {
        keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_SHIFT.0;
    }
    if modifiers.control {
        keys |= COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_CONTROL.0;
    }
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys)
}

/// Windows system cursor ids (`IDC_*`) as GPUI cursor styles.
fn cursor_style(id: u32) -> CursorStyle {
    match id {
        32513 => CursorStyle::IBeam,
        32515 => CursorStyle::Crosshair,
        32642 => CursorStyle::ResizeUpLeftDownRight,
        32643 => CursorStyle::ResizeUpRightDownLeft,
        32644 => CursorStyle::ResizeLeftRight,
        32645 => CursorStyle::ResizeUpDown,
        32648 => CursorStyle::OperationNotAllowed,
        32649 => CursorStyle::PointingHand,
        _ => CursorStyle::Arrow,
    }
}

/// The GPUI keystroke for a key-down the page received, when it is one an
/// app shortcut could use (a modifier other than Shift, or a function key).
fn accelerator(key: u32) -> Option<Keystroke> {
    let down = |vk: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(vk.0)) } < 0;
    let control = down(VK_CONTROL);
    let alt = down(VK_MENU);
    let platform = down(VK_LWIN) || down(VK_RWIN);
    let shift = down(VK_SHIFT);
    let name = match key {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key)?.to_ascii_lowercase().to_string(),
        0x70..=0x7B => format!("f{}", key - 0x6F),
        0x09 => "tab".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xBA => ";".into(),
        0xDE => "'".into(),
        0xC0 => "`".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        0xDC => "\\".into(),
        _ => return None,
    };
    if !(control || alt || platform || matches!(key, 0x70..=0x7B)) {
        return None;
    }
    let mut combo = String::new();
    for (held, prefix) in [
        (control, "ctrl-"),
        (alt, "alt-"),
        (platform, "win-"),
        (shift, "shift-"),
    ] {
        if held {
            combo.push_str(prefix);
        }
    }
    combo.push_str(&name);
    Keystroke::parse(&combo).ok()
}

/// Shortcuts go to the app while the page has the keyboard, except the
/// editing ones a text edit in the page needs (select all, copy, cut,
/// paste, undo, redo).
fn app_shortcut(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    let editing = modifiers.control
        && !modifiers.alt
        && !modifiers.platform
        && matches!(keystroke.key.as_str(), "a" | "c" | "v" | "x" | "z" | "y");
    !editing
}

impl super::DesignView {
    /// The page composites natively beneath GPUI's overlay plane; this
    /// element positions it and forwards the pointer input GPUI's hit
    /// testing delivers here, so a comment box over the page occludes it.
    pub(super) fn windows_page(
        &self,
        body: gpui::Stateful<gpui::Div>,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use gpui::prelude::*;
        let Some(native) = &self.native else {
            return body;
        };
        let host = native.handle();
        let geometry = self.geometry.clone();
        let viewport = self.viewport;
        let right_occlusion = self.right_occlusion;
        let entity = cx.entity().downgrade();
        let mut body = body.cursor(self.page_cursor).child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    // A GPUI overlay on the right is cropped out of the page.
                    let mut mask = window.content_mask().bounds;
                    let right = (window.viewport_size().width - right_occlusion).max(mask.left());
                    mask.size.width = mask.size.width.min(right - mask.left());
                    let layout = model::viewport_layout(f32::from(bounds.size.width), viewport);
                    let mut web = bounds;
                    web.size.width = gpui::px(layout.width);
                    web.origin.x = bounds.origin.x + (bounds.size.width - web.size.width) / 2.0;
                    geometry.set(Some(super::PageGeometry {
                        web,
                        area: bounds.intersect(&mask),
                        zoom: layout.zoom,
                    }));
                    let scale = window.scale_factor();
                    let composition = window.native_composition();
                    let page = Rc::downgrade(&host);
                    window.on_present(move || {
                        if let Some(page) = page.upgrade() {
                            page.sync(web, mask, scale, composition, layout.zoom);
                        }
                    });
                    // A drag that began in the page keeps extending its
                    // selection outside it, like a native child.
                    let capture = entity.clone();
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble
                            && !web.contains(&event.position)
                            && !cx.has_active_drag()
                        {
                            let _ = capture.update(cx, |this, _| {
                                if let Some(native) = &this.native
                                    && native.0.pressed()
                                {
                                    native.0.pointer(
                                        PointerKind::Move,
                                        event.position,
                                        None,
                                        event.modifiers,
                                        0,
                                    );
                                }
                            });
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            body = body
                .on_mouse_down(
                    button,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        if cx.has_active_drag() {
                            return;
                        }
                        if let Some(native) = &this.native
                            && native.0.pointer(
                                PointerKind::Down,
                                event.position,
                                Some(event.button),
                                event.modifiers,
                                event.click_count,
                            )
                        {
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                        if let Some(native) = this.native.as_ref().filter(|n| n.0.pressed()) {
                            native.0.pointer(
                                PointerKind::Up,
                                event.position,
                                Some(event.button),
                                event.modifiers,
                                0,
                            );
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_mouse_up_out(
                    button,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, _| {
                        if let Some(native) = this.native.as_ref().filter(|n| n.0.pressed()) {
                            native.0.pointer(
                                PointerKind::Up,
                                event.position,
                                Some(event.button),
                                event.modifiers,
                                0,
                            );
                        }
                    }),
                );
        }
        body.on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            if !cx.has_active_drag()
                && let Some(native) = &this.native
            {
                native
                    .0
                    .pointer(PointerKind::Move, event.position, None, event.modifiers, 0);
            }
        }))
        .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
            if let Some(native) = &this.native
                && native.0.wheel(event.position, event.delta, event.modifiers)
            {
                cx.stop_propagation();
            }
        }))
        .on_hover(cx.listener(|this, hovered: &bool, _, _| {
            if !*hovered && let Some(native) = &this.native {
                native.0.leave();
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_keys_stay_with_the_page() {
        let key = |combo: &str| Keystroke::parse(combo).unwrap();
        for combo in [
            "ctrl-c",
            "ctrl-v",
            "ctrl-x",
            "ctrl-a",
            "ctrl-z",
            "ctrl-shift-z",
            "ctrl-y",
        ] {
            assert!(!app_shortcut(&key(combo)), "{combo}");
        }
        for combo in ["ctrl-n", "ctrl-shift-p", "alt-c", "ctrl-,", "f5", "ctrl-k"] {
            assert!(app_shortcut(&key(combo)), "{combo}");
        }
    }

    #[test]
    fn cursors_map_to_gpui() {
        assert_eq!(cursor_style(32649), CursorStyle::PointingHand);
        assert_eq!(cursor_style(32515), CursorStyle::Crosshair);
        assert_eq!(cursor_style(1), CursorStyle::Arrow);
    }
}
