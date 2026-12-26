//! AppKit boundary for the Design view: a `WKWebView` of its own, never the
//! general browser's. It has a non-persistent data store, answers the
//! `halterio-design` scheme itself, refuses navigation outside the chat's
//! designs, and talks to its helper script only through a handler in a
//! private content world (docs/design/design-canvas.md §3).
//!
//! Native callbacks only enqueue [`NativeEvent`]s; the GPUI side reacts. The
//! hosting (a clip view under GPUI's overlay plane, synced on present) is the
//! browser's approach (`browser/macos.rs`), without Wry.
//!
//! Under [`ViewPolicy::Page`] the same view runs an agent's page, which is
//! hostile (docs/design/inline-html.md §4.6, §5). A page view is refused
//! unless every switch it depends on answers. They're fences, each with holes
//! of its own that the fixture measured, so nothing rests on one:
//!
//! - **A dead proxy on the page's data store** ([`cut_network`]) is the
//!   boundary. It holds in the network process, outside the process running the
//!   page, for everything that goes through that process, and leaves name
//!   resolution to a proxy that isn't there. It alone stopped every TCP path
//!   measured, with the CSP and the allow-list out. Its holes: loopback, which
//!   it skips, UDP, which it doesn't carry, and addresses on this Mac's own
//!   networks, where it wasn't seen to apply. Its port is the app's own
//!   ([`super::fence`]), because a port with nothing on it can be taken.
//! - **The CSP.** Its holes: styles in a UA shadow tree, and reports.
//! - **An empty `_setAllowedNetworkHosts:`.** It stops WebContent loading at
//!   all, which covers the CSP's holes. Its holes: sync XHR and QUIC, and
//!   shared workers, which are off.
//! - **UDP, and what connects without loading**: `_setPeerConnectionEnabled:`
//!   and the WebRTC script, each enough alone; `WebTransportEnabled`;
//!   `LinkPreconnect` (a `<link>`, or any click on a link, connects before the
//!   navigation policy is asked); `LinkDNSPrefetchEnabled`.
//!
//! `_webProcessIdentifier` is what stops a spinning page; nothing else does.
//! `SharedWorkerEnabled` is off because a shared worker runs in another
//! WebContent process, which that pid doesn't name. Only the occlusion switch
//! has a fallback: without it a hidden view renders through a timer for rAF.
//! `html-page-fixture` takes each out and shows what gets out.

use super::model::{self, NavDecision, ViewPolicy};
use crate::browser::model::Presentation;
use gpui::{Bounds, Pixels, Window};
use objc2::rc::Retained;
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, class, define_class,
    msg_send,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSEvent, NSImage, NSMenu,
    NSResponder, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSBundle, NSData, NSDictionary, NSError, NSHTTPURLResponse, NSNumber, NSObject, NSObjectProtocol,
    NSPoint, NSRect, NSSet, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKAudiovisualMediaTypes, WKNavigationDelegate, WKNavigationType, WKScriptMessage,
    WKScriptMessageHandler, WKSnapshotConfiguration, WKUIDelegate, WKURLSchemeHandler, WKURLSchemeTask,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
};

const BRIDGE_JS: &str = include_str!("bridge.js");
const RELAY_JS: &str = include_str!("relay.js");
/// Full-page snapshots stop here (points), like a very long page.
const MAX_SNAPSHOT_HEIGHT: f64 = 16_384.0;
/// Page-world, for a page in the renderer's window: if the view is hidden
/// after all, rAF runs on a timer and the page is told it's visible, so a
/// chart drawn in rAF isn't blank (§4.2: about 12 ticks a second).
const HIDDEN_PAGE_JS: &str = r#"(() => {
  if (document.visibilityState === "visible") return;
  let next = 0;
  const pending = new Map();
  window.requestAnimationFrame = (callback) => {
    const id = ++next;
    pending.set(id, setTimeout(() => {
      pending.delete(id);
      callback(performance.now());
    }, 16));
    return id;
  };
  window.cancelAnimationFrame = (id) => {
    clearTimeout(pending.get(id));
    pending.delete(id);
  };
  Object.defineProperty(document, "visibilityState", { get: () => "visible", configurable: true });
  Object.defineProperty(document, "hidden", { get: () => false, configurable: true });
})();"#;

pub(super) type Sender = tokio::sync::mpsc::UnboundedSender<NativeEvent>;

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
    /// A link past `model::PAGE_MAX_URL` was activated. It isn't copied, so
    /// this says only that it happened.
    LinkTooLong,
    /// The main frame committed to a new document at this URL.
    Committed(String),
    Started,
    Finished,
    Failed(String),
    /// The web process died; a `Failed` follows.
    Crashed,
}

fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

// ---- scheme handler ------------------------------------------------------------

type SchemeTask = ProtocolObject<dyn WKURLSchemeTask>;
/// See [`SchemeState::document_wanted`]. Shared with the navigation policy.
type DocumentWanted = Rc<RefCell<Option<String>>>;

struct SchemeState {
    tx: Sender,
    chat_id: String,
    policy: ViewPolicy,
    /// A page: the URL its host's load was allowed to fetch, which is one
    /// document. Without this a page can make the app copy it again and again,
    /// by a frameset's fragment navigation or a UA-shadow style naming `?1`,
    /// `?2`, …. It's the URL and not a flag, and it's set by the navigation
    /// policy, because a running page asking all the while could otherwise take
    /// the load out from under a Reload.
    document_wanted: DocumentWanted,
    next: Cell<u64>,
    /// Tasks WebKit started and hasn't stopped. Answers go only to tasks
    /// still here, so a stopped task is never touched (WebKit raises then).
    tasks: RefCell<HashMap<u64, Retained<SchemeTask>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioDesignSchemeHandler"]
    #[ivars = SchemeState]
    struct SchemeHandler;
    unsafe impl NSObjectProtocol for SchemeHandler {}
    unsafe impl WKURLSchemeHandler for SchemeHandler {
        #[unsafe(method(webView:startURLSchemeTask:))]
        fn start(&self, _view: &WKWebView, task: &SchemeTask) {
            self.start_task(task);
        }
        #[unsafe(method(webView:stopURLSchemeTask:))]
        fn stop(&self, _view: &WKWebView, task: &SchemeTask) {
            self.ivars()
                .tasks
                .borrow_mut()
                .retain(|_, kept| !std::ptr::eq(Retained::as_ptr(kept), task));
        }
    }
);

impl SchemeHandler {
    fn new(
        tx: Sender,
        chat_id: String,
        policy: ViewPolicy,
        document_wanted: DocumentWanted,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let object = mtm.alloc().set_ivars(SchemeState {
            tx,
            chat_id,
            policy,
            document_wanted,
            next: Cell::new(1),
            tasks: RefCell::new(HashMap::new()),
        });
        unsafe { msg_send![super(object), init] }
    }

    fn start_task(&self, task: &SchemeTask) {
        let url = unsafe { task.request().URL() }
            .and_then(|url| url.absoluteString())
            .map(|url| url.to_string())
            .unwrap_or_default();
        // Only files under designs/ (the engine refuses the rest too).
        let Some(path) = model::parse_design_url(&url, &self.ivars().chat_id)
            .ok()
            .filter(|path| model::is_servable_path(path))
        else {
            let policy = &self.ivars().policy;
            finish_task(task, policy, 404, "text/plain; charset=utf-8", b"Not found");
            return;
        };
        let policy = &self.ivars().policy;
        if matches!(policy, ViewPolicy::Page { .. }) && !self.take_document(&url) {
            tracing::debug!("a page asked for itself again");
            #[cfg(feature = "html-page-fixture")]
            super::FIXTURE_PAGE_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            finish_task(task, policy, 404, "text/plain; charset=utf-8", b"Not found");
            return;
        }
        let id = self.ivars().next.get();
        self.ivars().next.set(id + 1);
        let Some(retained) =
            (unsafe { Retained::retain(task as *const SchemeTask as *mut SchemeTask) })
        else {
            return;
        };
        self.ivars().tasks.borrow_mut().insert(id, retained);
        if self
            .ivars()
            .tx
            .send(NativeEvent::Asset { task: id, path })
            .is_err()
        {
            self.respond(id, Err("closed".into()));
        }
    }

    /// Whether `url` is the document the host's load is waiting for.
    fn take_document(&self, url: &str) -> bool {
        let mut wanted = self.ivars().document_wanted.borrow_mut();
        let matches = wanted
            .as_deref()
            .is_some_and(|wanted| model::is_wanted_document(wanted, url));
        if matches {
            wanted.take();
        }
        matches
    }

    fn respond(&self, id: u64, result: Result<(String, Vec<u8>), String>) {
        let Some(task) = self.ivars().tasks.borrow_mut().remove(&id) else {
            return; // stopped meanwhile
        };
        let policy = &self.ivars().policy;
        match result {
            Ok((mime, bytes)) => finish_task(&task, policy, 200, &mime, &bytes),
            Err(_) => finish_task(&task, policy, 404, "text/plain; charset=utf-8", b"Not found"),
        }
    }
}

fn finish_task(task: &SchemeTask, policy: &ViewPolicy, status: isize, mime: &str, body: &[u8]) {
    unsafe {
        let request: Retained<NSURLRequest> = task.request();
        let Some(url) = request.URL() else {
            let error = NSError::new(-1100, &ns("NSURLErrorDomain"));
            task.didFailWithError(&error);
            return;
        };
        let length = body.len().to_string();
        let mut keys = vec![
            ns("Content-Type"),
            ns("Content-Length"),
            ns("Cache-Control"),
        ];
        let mut values = vec![ns(mime), ns(&length), ns("no-store")];
        // Documents may only connect back to the chat's designs (§3).
        if status == 200
            && let Some(csp) = policy.csp_for(mime)
        {
            keys.push(ns("Content-Security-Policy"));
            values.push(ns(csp));
        }
        let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
        let values: Vec<&NSString> = values.iter().map(|value| &**value).collect();
        let headers = NSDictionary::from_slices(&keys, &values);
        let Some(response) = NSHTTPURLResponse::initWithURL_statusCode_HTTPVersion_headerFields(
            NSHTTPURLResponse::alloc(),
            &url,
            status,
            Some(&ns("HTTP/1.1")),
            Some(&headers),
        ) else {
            let error = NSError::new(-1, &ns("NSURLErrorDomain"));
            task.didFailWithError(&error);
            return;
        };
        task.didReceiveResponse(&response);
        task.didReceiveData(&NSData::with_bytes(body));
        task.didFinish();
    }
}

// ---- helper messages -------------------------------------------------------------

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioDesignMessageHandler"]
    #[ivars = Sender]
    struct MessageHandler;
    unsafe impl NSObjectProtocol for MessageHandler {}
    unsafe impl WKScriptMessageHandler for MessageHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            unsafe {
                // Registered in the private world only; check anyway.
                let world = message.world().name().map(|name| name.to_string());
                if world.as_deref() != Some(model::WORLD_NAME) || !message.frameInfo().isMainFrame()
                {
                    return;
                }
                let body = message.body();
                let Some(text) = body.downcast_ref::<NSString>() else {
                    return;
                };
                // UTF-16 length bounds the UTF-8 one from below; Rust re-checks.
                if text.length() > model::MAX_MESSAGE_BYTES {
                    return;
                }
                let _ = self.ivars().send(NativeEvent::Message(text.to_string()));
            }
        }
    }
);

impl MessageHandler {
    fn new(tx: Sender, mtm: MainThreadMarker) -> Retained<Self> {
        let object = mtm.alloc().set_ivars(tx);
        unsafe { msg_send![super(object), init] }
    }
}

// ---- navigation policy -------------------------------------------------------------

struct NavigationState {
    tx: Sender,
    chat_id: String,
    policy: ViewPolicy,
    /// The host asked for a load or reload, which a page's own URL needs.
    host_load: Cell<bool>,
    document_wanted: DocumentWanted,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioDesignNavigation"]
    #[ivars = NavigationState]
    struct Navigation;
    unsafe impl NSObjectProtocol for Navigation {}
    unsafe impl WKNavigationDelegate for Navigation {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn policy(
            &self,
            view: &WKWebView,
            action: &WKNavigationAction,
            decision: &block2::Block<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let (url, too_long, top_level, link, reload) = unsafe {
                let url = action.request().URL().and_then(|u| u.absoluteString());
                let too_long = url
                    .as_ref()
                    .is_some_and(|u| !self.ivars().policy.url_fits(u.length()));
                let url = url
                    .filter(|_| !too_long)
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                // No target frame: a new-window request, treated as top level.
                let top_level = action.targetFrame().is_none_or(|frame| frame.isMainFrame());
                let kind = action.navigationType();
                (
                    url,
                    too_long,
                    top_level,
                    kind == WKNavigationType::LinkActivated,
                    kind == WKNavigationType::Reload,
                )
            };
            let state = self.ivars();
            if too_long && top_level && link {
                let _ = state.tx.send(NativeEvent::LinkTooLong);
            }
            let policy = match state
                .policy
                .navigation(&url, &state.chat_id, top_level, link)
            {
                NavDecision::Allow => {
                    let current = unsafe { view.URL() }
                        .and_then(|url| url.absoluteString())
                        .map(|url| url.to_string());
                    let asked = state.host_load.replace(false);
                    if state
                        .policy
                        .load_allowed(&url, current.as_deref(), reload, asked)
                    {
                        if asked {
                            *state.document_wanted.borrow_mut() = Some(url.clone());
                        }
                        WKNavigationActionPolicy::Allow
                    } else {
                        tracing::debug!(%url, "a page's own load refused");
                        WKNavigationActionPolicy::Cancel
                    }
                }
                NavDecision::OpenExternal(url) => {
                    let _ = state.tx.send(NativeEvent::OpenExternal(url));
                    WKNavigationActionPolicy::Cancel
                }
                NavDecision::Cancel => {
                    tracing::debug!(%url, "design navigation refused");
                    WKNavigationActionPolicy::Cancel
                }
            };
            decision.call((policy,));
        }
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            let _ = self.ivars().tx.send(NativeEvent::Started);
        }
        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
            // The document actually loaded (a clicked link between designs
            // included); `history.pushState` doesn't come through here.
            let url = unsafe { view.URL() }
                .and_then(|url| url.absoluteString())
                .map(|url| url.to_string())
                .unwrap_or_default();
            let _ = self.ivars().tx.send(NativeEvent::Committed(url));
        }
        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>) {
            let _ = self.ivars().tx.send(NativeEvent::Finished);
        }
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn provisional_error(
            &self,
            _view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            // -999 is a cancelled load (a newer one replaced it); 102 a refused one.
            if error.code() != -999 && error.code() != 102 {
                tracing::warn!(domain = %error.domain(), code = error.code(), "design load failed");
                let _ = self.ivars().tx.send(NativeEvent::Failed(
                    "This design couldn’t be loaded. Check that the file exists, then reload."
                        .into(),
                ));
            }
        }
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn navigation_error(
            &self,
            _view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            if error.code() != -999 && error.code() != 102 {
                tracing::warn!(domain = %error.domain(), code = error.code(), "design navigation failed");
                let _ = self.ivars().tx.send(NativeEvent::Failed(
                    "The design stopped loading. Reload to try again.".into(),
                ));
            }
        }
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, _view: &WKWebView) {
            let _ = self.ivars().tx.send(NativeEvent::Crashed);
            let _ = self.ivars().tx.send(NativeEvent::Failed(
                "The design stopped responding. Reload to continue.".into(),
            ));
        }
    }
);

impl Navigation {
    fn new(
        tx: Sender,
        chat_id: String,
        policy: ViewPolicy,
        document_wanted: DocumentWanted,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let object = mtm.alloc().set_ivars(NavigationState {
            tx,
            chat_id,
            policy,
            host_load: Cell::new(false),
            document_wanted,
        });
        unsafe { msg_send![super(object), init] }
    }
}

// Pages only. `window.open` never reaches the navigation policy (§4.2): it
// asks here for a view to open in, and the answer is always no.
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioPageWindows"]
    struct PageWindows;
    unsafe impl NSObjectProtocol for PageWindows {}
    unsafe impl WKUIDelegate for PageWindows {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create(
            &self,
            _view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            _action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            #[cfg(feature = "html-page-fixture")]
            super::FIXTURE_POPUPS_REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::debug!("page window refused");
            None
        }
    }
);

impl PageWindows {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![super(mtm.alloc().set_ivars(())), init] }
    }
}

// A page view: a `WKWebView` with no context menu. Items like Download Linked
// File go straight to WebKit, past the confirmation a link needs.
define_class!(
    #[unsafe(super(WKWebView, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioPageWebView"]
    struct PageWebView;
    impl PageWebView {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, _event: &NSEvent) {
            #[cfg(feature = "html-page-fixture")]
            super::FIXTURE_MENUS_EMPTIED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            menu.removeAllItems();
        }
    }
);

impl PageWebView {
    fn create(configuration: &WKWebViewConfiguration, mtm: MainThreadMarker) -> Retained<WKWebView> {
        let view: Retained<Self> = unsafe {
            msg_send![
                super(mtm.alloc().set_ivars(())),
                initWithFrame: NSRect::ZERO,
                configuration: configuration
            ]
        };
        view.into_super()
    }
}

/// WebKit features a page can't run with, because they go around a fence.
/// `html-page-fixture`'s layers show three: `LinkPreconnect` connects from a
/// `<link>` and from `a.click()`; `WebTransportEnabled` sends QUIC, which neither
/// the proxy nor the allow-list stops; and `SharedWorkerEnabled` starts a process
/// [`Host::kill`] can't name, where a catastrophic regex outlived the page by a
/// second, and which the allow-list doesn't reach. `LinkDNSPrefetchEnabled` is
/// DNS's one fence, which the fixture watches over mDNS.
/// `_setDNSPrefetchingEnabled:` is an empty stub, so it's no fence at all.
const REQUIRED_OFF: [&str; 4] = [
    "LinkPreconnect",
    "LinkDNSPrefetchEnabled",
    "WebTransportEnabled",
    "SharedWorkerEnabled",
];
/// Off too where they exist, for defence in depth, with nothing measured to
/// say they matter. `HTTPEquivEnabled` in particular does not stop `report-to`
/// from a `<meta>`, or a `<meta>` CSP: on WebKit 21624 both still apply with it
/// off, by this route or `WKPreferencesSetHTTPEquivEnabled`. An OS without one
/// has nothing to turn off, and logs which it was.
const ALSO_OFF: [&str; 5] = [
    "HTTPEquivEnabled",
    "LinkPreconnectEarlyHintsEnabled",
    "LinkPrefetchEnabled",
    "SpeculationRulesPrefetchEnabled",
    "SpeechSynthesisAPIEnabled",
];

type NwObject = *mut AnyObject;

/// Network.framework's proxy functions (macOS 14), looked up because the app
/// still launches on older systems. `None` is a system that can't do this.
fn proxy_functions() -> Option<(
    unsafe extern "C" fn(*const std::ffi::c_char, *const std::ffi::c_char) -> NwObject,
    unsafe extern "C" fn(NwObject) -> NwObject,
)> {
    unsafe {
        libc::dlopen(
            c"/System/Library/Frameworks/Network.framework/Network".as_ptr(),
            libc::RTLD_LAZY,
        );
        let endpoint = libc::dlsym(libc::RTLD_DEFAULT, c"nw_endpoint_create_host".as_ptr());
        let proxy = libc::dlsym(libc::RTLD_DEFAULT, c"nw_proxy_config_create_socksv5".as_ptr());
        if endpoint.is_null() || proxy.is_null() {
            return None;
        }
        Some((std::mem::transmute(endpoint), std::mem::transmute(proxy)))
    }
}

/// Point a page's data store at a SOCKS proxy that isn't there, on a port the
/// app holds itself ([`super::fence`]). Unlike the CSP and the allow-list, this
/// holds in the network process, outside the process running the page's
/// scripts, and SOCKS leaves name resolution to the proxy.
///
/// Nothing here shows it took: `proxyConfigurations` returns what was stored,
/// and the network process drops the setting silently if it can't apply it.
/// What shows it is the fence seeing a connection with the other fences out,
/// which the fixture's layers require.
///
/// # Safety
/// Must run on the main thread, with `store` not yet in use.
unsafe fn cut_network(store: &WKWebsiteDataStore) -> Result<(), String> {
    let unsafe_host = || "This version of macOS can’t run pages safely.".to_string();
    let (endpoint, proxy) = proxy_functions().ok_or_else(unsafe_host)?;
    let port = super::fence::port().ok_or_else(unsafe_host)?;
    let port = std::ffi::CString::new(port.to_string()).map_err(|_| unsafe_host())?;
    unsafe {
        let endpoint = endpoint(c"127.0.0.1".as_ptr(), port.as_ptr());
        let endpoint = Retained::from_raw(endpoint).ok_or_else(unsafe_host)?;
        let proxy = proxy(Retained::as_ptr(&endpoint).cast_mut());
        let proxy = Retained::from_raw(proxy).ok_or_else(unsafe_host)?;
        let proxies = objc2_foundation::NSArray::from_retained_slice(&[proxy]);
        let _: () = msg_send![store, setProxyConfigurations: &*proxies];
    }
    Ok(())
}

/// `+[WKPreferences _features]` with these keys, by key.
fn page_features(keys: &[&str]) -> Vec<(String, Retained<AnyObject>)> {
    let Some(class) = AnyClass::get(c"WKPreferences") else {
        return Vec::new();
    };
    if !class.metaclass().responds_to(objc2::sel!(_features)) {
        return Vec::new();
    }
    let features: Retained<objc2_foundation::NSArray<AnyObject>> =
        unsafe { msg_send![class, _features] };
    features
        .iter()
        .filter_map(|feature| {
            let key: Retained<NSString> = unsafe { msg_send![&*feature, key] };
            let key = key.to_string();
            keys.contains(&key.as_str()).then_some((key, feature))
        })
        .collect()
}

/// The private switches a page view can't run without, by class, so a page
/// is refused before any of it runs (see the module docs).
pub(super) fn page_host_ready() -> bool {
    thread_local! {
        static READY: std::cell::OnceCell<bool> = const { std::cell::OnceCell::new() };
    }
    READY.with(|ready| {
        *ready.get_or_init(|| {
            // Looked up, not `class!`, which aborts: a missing class is a no.
            let (Some(preferences), Some(view), Some(configuration), Some(store)) = (
                AnyClass::get(c"WKPreferences"),
                AnyClass::get(c"WKWebView"),
                AnyClass::get(c"WKWebViewConfiguration"),
                AnyClass::get(c"WKWebsiteDataStore"),
            ) else {
                return false;
            };
            proxy_functions().is_some()
                && store.responds_to(objc2::sel!(setProxyConfigurations:))
                && configuration.responds_to(objc2::sel!(_setAllowedNetworkHosts:))
                && configuration.responds_to(objc2::sel!(_allowedNetworkHosts))
                && preferences.responds_to(objc2::sel!(_setPeerConnectionEnabled:))
                && preferences.responds_to(objc2::sel!(_setEnabled:forFeature:))
                && preferences.responds_to(objc2::sel!(_isEnabledForFeature:))
                && view.responds_to(objc2::sel!(_webProcessIdentifier))
                && page_features(&REQUIRED_OFF).len() == REQUIRED_OFF.len()
        })
    })
}

/// Turn off what a page must not have. Must run before the view is created
/// from `configuration`, which copies it.
///
/// # Safety
/// Calls private `WKPreferences` selectors, each checked first.
unsafe fn harden_page(configuration: &WKWebViewConfiguration) -> Result<(), String> {
    let unsafe_host = || "This version of macOS can’t run pages safely.".to_string();
    if !page_host_ready() {
        return Err(unsafe_host());
    }
    let layer = model::page_layer;
    unsafe {
        // No host at all: WebContent loads nothing from the network, by
        // whatever path skips the CSP. `halterio-design:` isn't `http`, so the
        // page itself still loads.
        if layer("network-hosts") {
            let none = NSSet::<NSString>::new();
            let _: () = msg_send![configuration, _setAllowedNetworkHosts: &*none];
            let hosts: Option<Retained<NSSet<NSString>>> =
                msg_send![configuration, _allowedNetworkHosts];
            if hosts.is_none_or(|hosts| hosts.count() != 0) {
                return Err(unsafe_host());
            }
        }
        configuration.setAllowsAirPlayForMediaPlayback(false);
        // A row scrolling into view mustn't make a sound.
        if layer("media-gesture") {
            configuration
                .setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
        }
        let preferences = configuration.preferences();
        if layer("open-refused") {
            preferences.setJavaScriptCanOpenWindowsAutomatically(false);
        }
        if layer("webrtc-switch") {
            let _: () = msg_send![&*preferences, _setPeerConnectionEnabled: false];
        }
        // Where the getters exist, a setter that stopped working is caught.
        let class = preferences.class();
        let peer = layer("webrtc-switch")
            && class.responds_to(objc2::sel!(_peerConnectionEnabled))
            && msg_send![&*preferences, _peerConnectionEnabled];
        if peer {
            return Err(unsafe_host());
        }
        let keys: Vec<&str> = REQUIRED_OFF
            .iter()
            .chain(&ALSO_OFF)
            .copied()
            .filter(|key| layer(key))
            .collect();
        let features = page_features(&keys);
        for key in &keys {
            if !features.iter().any(|(found, _)| found == key) {
                tracing::warn!(%key, "a page feature isn't in this WebKit");
            }
        }
        #[cfg(feature = "html-page-fixture")]
        let mut off = Vec::new();
        for (key, feature) in features {
            let _: () = msg_send![&*preferences, _setEnabled: false, forFeature: &*feature];
            let enabled: bool = msg_send![&*preferences, _isEnabledForFeature: &*feature];
            if enabled {
                tracing::warn!(%key, "a page feature stayed on");
                return Err(unsafe_host());
            }
            #[cfg(feature = "html-page-fixture")]
            off.push(key);
        }
        #[cfg(feature = "html-page-fixture")]
        {
            *super::FIXTURE_FEATURES_OFF.lock().unwrap() = off;
        }
    }
    Ok(())
}

// ---- hosting -----------------------------------------------------------------------

struct ClipState {
    dragging: Cell<bool>,
    region: Cell<NSRect>,
    resize_inset: Cell<f64>,
}

// Clips the page to GPUI's paint mask; passes pointer events back to GPUI
// outside it and during app drags.
define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "HalterioDesignClipView"]
    #[ivars = ClipState]
    struct ClipView;
    impl ClipView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let region = self.ivars().region.get();
            if self.ivars().dragging.get()
                || point.x < region.origin.x + self.ivars().resize_inset.get() || point.x >= region.origin.x + region.size.width
                || point.y < region.origin.y || point.y >= region.origin.y + region.size.height
            { std::ptr::null_mut() }
            else { unsafe { msg_send![super(self), hitTest: point] } }
        }
    }
);

pub(super) struct NativeDesign(Rc<RefCell<Host>>);

pub(super) struct Host {
    view: Retained<WKWebView>,
    world: Retained<WKContentWorld>,
    controller: Retained<WKUserContentController>,
    scheme: Retained<SchemeHandler>,
    _navigation: Retained<Navigation>,
    _messages: Retained<MessageHandler>,
    _windows: Option<Retained<PageWindows>>,
    /// A page, whose process dies with the view (freeing it doesn't stop a
    /// spinning page, §4.2).
    page: bool,
    /// Hosted in the renderer's window: no GPUI window, sync or overlay.
    offscreen: bool,
    /// Offscreen, but the view stays hidden: the occlusion switch is gone.
    hide_offscreen: bool,
    /// The app window's scale, which the renderer's window doesn't share.
    render_scale: Option<f64>,
    /// The process [`Host::kill`] killed hasn't been replaced since. Set only
    /// by a real kill: a view with no process yet still has one to come.
    killed: Cell<bool>,
    clip: Retained<ClipView>,
    clip_mask: Retained<AnyObject>,
    parent: Retained<NSView>,
    bounds: Option<Bounds<Pixels>>,
    visible_bounds: Option<Bounds<Pixels>>,
    zoom: f64,
    presentation: Presentation,
    /// A document has finished loading at least once.
    shown: bool,
    failed: bool,
    pending_scroll: Rc<Cell<Option<(f64, f64)>>>,
    /// A full-page snapshot has the view resized; leave its frame alone.
    capturing: Rc<Cell<bool>>,
    /// Snapshots run one at a time; these wait their turn.
    snapshots: VecDeque<SnapshotJob>,
    /// The snapshot running, by number.
    snapshot_running: Option<u64>,
    snapshot_count: u64,
    /// The reload waiting for the page's scroll position, by number; a
    /// page that doesn't answer is reloaded without it ([`NativeDesign::reload_now`]).
    reload_waiting: Option<u64>,
    reload_count: u64,
}

/// A snapshot that isn't a PNG yet: the encoding is left for off the UI
/// thread, because a noisy page takes long enough to feel on every render.
pub(super) struct RawSnapshot(Retained<NSImage>);

// SAFETY: nothing else holds this image once WebKit has handed it over, and
// `NSImage` may be used from another thread as long as it isn't shared.
unsafe impl Send for RawSnapshot {}

/// WebKit's `CFBundleVersion`, from the bundle of the class pages use, so
/// it's the framework that's loaded and not a path. If WebKit isn't loaded yet
/// it's loaded here; if it can't be, or says nothing, that's `None`.
pub(super) fn webkit_version() -> Option<String> {
    let class = AnyClass::get(c"WKWebView").or_else(|| {
        let path = c"/System/Library/Frameworks/WebKit.framework/WebKit";
        unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        AnyClass::get(c"WKWebView")
    })?;
    let info = unsafe { NSBundle::bundleForClass(class) }.infoDictionary()?;
    let version = info.objectForKey(&ns("CFBundleVersion"))?;
    version.downcast_ref::<NSString>().map(NSString::to_string)
}

pub(super) fn encode_snapshot(raw: RawSnapshot) -> Result<Vec<u8>, String> {
    autoreleasepool(|_| png_of(&raw.0))
}

type SnapshotDone = Box<dyn FnOnce(Result<RawSnapshot, String>)>;

struct SnapshotJob {
    id: u64,
    full_page: bool,
    limits: model::SnapshotLimits,
    done: SnapshotDone,
}

fn parent_view(window: &Window) -> Result<Retained<NSView>, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return Err("Not an AppKit window".into());
    };
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
        .ok_or_else(|| "The window has no view".into())
}

/// The renderer's window. It's never shown on any display, never key and
/// takes no input; it exists so a page really renders: in a hidden view rAF
/// never fires and library charts come out blank (§4.2).
fn render_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    RENDER_WINDOW.with_borrow_mut(|slot| {
        slot.get_or_insert_with(|| {
            let frame = NSRect::new(NSPoint::new(-30_000.0, -30_000.0), NSSize::new(800.0, 800.0));
            // Borderless, so it can't become key either.
            let window = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    frame,
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            window.setExcludedFromWindowsMenu(true);
            window.setIgnoresMouseEvents(true);
            window.setHasShadow(false);
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::IgnoresCycle,
            );
            window.orderFrontRegardless();
            window
        })
        .clone()
    })
}

thread_local! {
    static RENDER_WINDOW: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

/// The renderer went idle: nothing of it stays around.
pub(super) fn close_render_window() {
    if let Some(window) = RENDER_WINDOW.with_borrow_mut(Option::take) {
        window.close();
    }
}

impl NativeDesign {
    pub fn new(
        window: &Window,
        chat_id: &str,
        policy: &ViewPolicy,
        tx: Sender,
    ) -> Result<Self, String> {
        let mtm =
            MainThreadMarker::new().ok_or("The design view must be created on the main thread")?;
        if !model::valid_chat_id(chat_id) {
            return Err("This chat can’t show designs".into());
        }
        let page = matches!(policy, ViewPolicy::Page { .. });
        let offscreen = matches!(
            policy,
            ViewPolicy::Page {
                offscreen: true,
                ..
            }
        );
        let parent = if offscreen {
            render_window(mtm)
                .contentView()
                .ok_or("The renderer's window has no view")?
        } else {
            let parent = parent_view(window)?;
            window
                .enable_scene_overlay()
                .map_err(|error| error.to_string())?;
            parent
        };
        let document_wanted = DocumentWanted::default();
        let scheme = SchemeHandler::new(
            tx.clone(),
            chat_id.to_string(),
            policy.clone(),
            document_wanted.clone(),
            mtm,
        );
        let navigation = Navigation::new(
            tx.clone(),
            chat_id.to_string(),
            policy.clone(),
            document_wanted,
            mtm,
        );
        let messages = MessageHandler::new(tx, mtm);
        let windows = page.then(|| PageWindows::new(mtm));
        let mut hide_offscreen = false;
        let (view, world, controller) = unsafe {
            let configuration = WKWebViewConfiguration::new(mtm);
            // Never the browser's profile: nothing persists, nothing is shared.
            let store = WKWebsiteDataStore::nonPersistentDataStore(mtm);
            if page && model::page_layer("dead-proxy") {
                cut_network(&store)?;
            }
            configuration.setWebsiteDataStore(&store);
            configuration.setURLSchemeHandler_forURLScheme(
                Some(ProtocolObject::from_ref(&*scheme)),
                &ns(model::SCHEME),
            );
            let world = WKContentWorld::worldWithName(&ns(model::WORLD_NAME), mtm);
            let controller = WKUserContentController::new(mtm);
            if let ViewPolicy::Page { world_script, .. } = policy {
                // Ahead of every script of the page, in every frame.
                if model::page_layer("page-script") {
                    controller.addUserScript(
                        &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                            WKUserScript::alloc(mtm),
                            &ns(model::PAGE_WORLD_SCRIPT),
                            WKUserScriptInjectionTime::AtDocumentStart,
                            false,
                            &WKContentWorld::pageWorld(mtm),
                        ),
                    );
                }
                if offscreen {
                    controller.addUserScript(
                        &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                            WKUserScript::alloc(mtm),
                            &ns(HIDDEN_PAGE_JS),
                            WKUserScriptInjectionTime::AtDocumentStart,
                            true,
                            &WKContentWorld::pageWorld(mtm),
                        ),
                    );
                }
                controller.addUserScript(
                    &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &ns(world_script),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        true,
                        &world,
                    ),
                );
            }
            // The helper first, so its relay listener exists before the relay.
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &ns(BRIDGE_JS),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &world,
                ),
            );
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &ns(RELAY_JS),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &WKContentWorld::pageWorld(mtm),
                ),
            );
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*messages),
                &world,
                &ns(model::HANDLER_NAME),
            );
            configuration.setUserContentController(&controller);
            if page {
                harden_page(&configuration)?;
            }
            let view = if page {
                PageWebView::create(&configuration, mtm)
            } else {
                WKWebView::initWithFrame_configuration(
                    WKWebView::alloc(mtm),
                    NSRect::ZERO,
                    &configuration,
                )
            };
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation)));
            view.setAllowsBackForwardNavigationGestures(false);
            // Captures run with the screen locked, where WebKit soon treats
            // the window as occluded and drops the page's layers.
            #[cfg(feature = "design-fixture")]
            {
                let spi = objc2::sel!(_setWindowOcclusionDetectionEnabled:);
                let available: bool = msg_send![&*view, respondsToSelector: spi];
                if available {
                    let _: () = msg_send![&*view, _setWindowOcclusionDetectionEnabled: false];
                }
            }
            if let Some(windows) = &windows {
                view.setUIDelegate(Some(ProtocolObject::from_ref(&**windows)));
                // A file dropped on a page would reach its scripts.
                view.unregisterDraggedTypes();
                // A preview would load the link, past its confirmation.
                view.setAllowsLinkPreview(false);
            }
            if offscreen {
                // Rendering needs a view that isn't hidden, in a window that
                // isn't treated as occluded on a machine that isn't drawing.
                let spi = objc2::sel!(_setWindowOcclusionDetectionEnabled:);
                let available: bool = msg_send![&*view, respondsToSelector: spi];
                if available && model::page_layer("occlusion-off") {
                    let _: () = msg_send![&*view, _setWindowOcclusionDetectionEnabled: false];
                } else {
                    hide_offscreen = true;
                }
            }
            #[cfg(debug_assertions)]
            {
                let inspectable: bool =
                    msg_send![&*view, respondsToSelector: objc2::sel!(setInspectable:)];
                if inspectable {
                    view.setInspectable(true);
                }
            }
            (view, world, controller)
        };

        let clip: Retained<ClipView> = unsafe {
            let object = mtm.alloc().set_ivars(ClipState {
                dragging: Cell::new(false),
                region: Cell::new(NSRect::ZERO),
                resize_inset: Cell::new(0.0),
            });
            msg_send![super(object), initWithFrame: NSRect::ZERO]
        };
        clip.setWantsLayer(true);
        clip.setAutoresizesSubviews(false);
        let clip_mask: Retained<AnyObject> = unsafe { msg_send![class!(CALayer), new] };
        // Nothing to clip to in the renderer's window; the view grows to
        // capture a page taller than the window.
        if !offscreen {
            unsafe {
                let color = NSColor::blackColor().CGColor();
                let _: () = msg_send![&*clip_mask, setBackgroundColor: &*color];
                let layer: *mut AnyObject = msg_send![&*clip, layer];
                let _: () = msg_send![layer, setMasksToBounds: true];
                let _: () = msg_send![layer, setMask: &*clip_mask];
            }
        }
        clip.setHidden(!offscreen || hide_offscreen);
        parent.addSubview(&clip);
        // Beneath the shared GPUI overlay plane, like browser pages.
        for sibling in parent.subviews() {
            if sibling.class().name() == c"GPUIOverlayView" {
                parent.addSubview_positioned_relativeTo(
                    &clip,
                    NSWindowOrderingMode::Below,
                    Some(&sibling),
                );
                break;
            }
        }
        clip.addSubview(&view);
        Ok(Self(Rc::new(RefCell::new(Host {
            view,
            world,
            controller,
            scheme,
            _navigation: navigation,
            _messages: messages,
            _windows: windows,
            page,
            offscreen,
            hide_offscreen,
            render_scale: None,
            killed: Cell::new(false),
            clip,
            clip_mask,
            parent,
            bounds: None,
            visible_bounds: None,
            zoom: 1.0,
            presentation: Presentation::Hidden,
            shown: false,
            failed: false,
            pending_scroll: Rc::new(Cell::new(None)),
            capturing: Rc::new(Cell::new(false)),
            snapshots: VecDeque::new(),
            snapshot_running: None,
            snapshot_count: 0,
            reload_waiting: None,
            reload_count: 0,
        }))))
    }

    pub fn handle(&self) -> Rc<RefCell<Host>> {
        self.0.clone()
    }

    pub fn load(&self, url: &str) -> Result<(), String> {
        let mut host = self.0.borrow_mut();
        let url = NSURL::URLWithString(&ns(url)).ok_or("Invalid design URL")?;
        host.pending_scroll.set(None);
        host.failed = false;
        host.expect_load();
        unsafe {
            host.view.loadRequest(&NSURLRequest::requestWithURL(&url));
        }
        host.update_visibility();
        Ok(())
    }

    /// Reload, coming back to the same scroll position. Returns the
    /// reload's number while it waits for the page to say where it's
    /// scrolled: pass it to [`Self::reload_now`] after a moment, so a page
    /// that doesn't answer (a busy script) still reloads.
    pub fn reload(&self) -> Option<u64> {
        let mut host = self.0.borrow_mut();
        host.failed = false;
        host.update_visibility();
        if !host.shown {
            host.reload_waiting = None;
            host.reload_view();
            return None;
        }
        host.reload_count += 1;
        let token = host.reload_count;
        host.reload_waiting = Some(token);
        let handle = Rc::downgrade(&self.0);
        host.evaluate(
            "__halterioDesign.metrics()",
            Some(Box::new(move |result| {
                let Some(handle) = handle.upgrade() else {
                    return;
                };
                let mut host = handle.borrow_mut();
                if host.reload_waiting != Some(token) {
                    return; // reloaded without it already
                }
                host.reload_waiting = None;
                if let Some((x, y)) = result.ok().flatten().and_then(|json| scroll_of(&json)) {
                    host.pending_scroll.set(Some((x, y)));
                }
                host.reload_view();
            })),
        );
        Some(token)
    }

    /// Reload `token`'s reload now, without restoring scroll, if the page
    /// still hasn't answered.
    pub fn reload_now(&self, token: u64) {
        let mut host = self.0.borrow_mut();
        if host.reload_waiting == Some(token) {
            host.reload_waiting = None;
            tracing::debug!("design page didn't report its scroll; reloading without it");
            host.reload_view();
        }
    }

    /// The scheme task `id` is still waiting for an answer (not stopped).
    pub fn wants_asset(&self, id: u64) -> bool {
        self.0
            .borrow()
            .scheme
            .ivars()
            .tasks
            .borrow()
            .contains_key(&id)
    }

    pub fn respond(&self, task: u64, result: Result<(String, Vec<u8>), String>) {
        let scheme = self.0.borrow().scheme.clone();
        scheme.respond(task, result);
    }

    /// Page appearance: `prefers-color-scheme` follows this.
    pub fn set_dark(&self, dark: bool) {
        let name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        self.0
            .borrow()
            .view
            .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
    }

    /// The app window's scale, for a page in the renderer's window.
    pub fn set_render_scale(&self, scale: f32) {
        self.0.borrow_mut().render_scale = Some(f64::from(scale));
    }

    /// Run `script` in the helper's world; nothing comes back.
    pub fn run_in_world(&self, script: &str) {
        self.0.borrow().evaluate(script, None);
    }

    /// End the web process now, hung or not.
    pub fn kill(&self) {
        self.0.borrow().kill();
    }

    pub fn present(&self, presentation: Presentation) {
        let mut host = self.0.borrow_mut();
        host.presentation = presentation;
        host.clip
            .ivars()
            .dragging
            .set(presentation == Presentation::Passthrough);
        host.update_visibility();
    }

    pub fn finished(&self) {
        let mut host = self.0.borrow_mut();
        host.shown = true;
        host.update_visibility();
    }

    pub fn failed(&self) {
        let mut host = self.0.borrow_mut();
        host.failed = true;
        host.update_visibility();
    }

    /// After the helper's `loaded`: put the mode back and restore scroll.
    pub fn loaded(&self, mode: model::DesignMode) {
        let host = self.0.borrow();
        if mode != model::DesignMode::Browse {
            host.set_mode(mode);
        }
        if let Some((x, y)) = host.pending_scroll.take() {
            host.evaluate(&format!("__halterioDesign.restoreScroll({x}, {y})"), None);
        }
    }

    pub fn set_mode(&self, mode: model::DesignMode) {
        self.0.borrow().set_mode(mode);
    }

    pub fn set_var(&self, name: &str, value: &str) {
        let (Ok(name), Ok(value)) = (serde_json::to_string(name), serde_json::to_string(value))
        else {
            return;
        };
        self.0
            .borrow()
            .evaluate(&format!("__halterioDesign.setVar({name}, {value})"), None);
    }

    /// A PNG of the design: the visible viewport, or (`full_page`) the
    /// document's whole height, up to [`MAX_SNAPSHOT_HEIGHT`] points. It's
    /// drawn at the page's own scale (CSS px × the screen's backing scale,
    /// whatever the pane's zoom), scaled down to fit `limits`. Snapshots
    /// run one at a time, so one never sees the view a full-page one grew.
    pub fn snapshot(
        &self,
        full_page: bool,
        limits: model::SnapshotLimits,
        done: SnapshotDone,
    ) -> u64 {
        let mut host = self.0.borrow_mut();
        host.snapshot_count += 1;
        let id = host.snapshot_count;
        host.snapshots.push_back(SnapshotJob {
            id,
            full_page,
            limits,
            done,
        });
        let idle = host.snapshot_running.is_none();
        drop(host);
        if idle {
            next_snapshot(self.0.clone());
        }
        id
    }

    /// Give up on snapshot `id` (its caller stopped waiting): drop it if it
    /// hasn't started; if it's running (a page that never answers), let
    /// the next one go and have the next sync place the view again.
    pub fn abandon_snapshot(&self, id: u64) {
        let mut host = self.0.borrow_mut();
        host.snapshots.retain(|job| job.id != id);
        if host.snapshot_running != Some(id) {
            return;
        }
        host.snapshot_running = None;
        if host.capturing.replace(false) {
            host.bounds = None;
        }
        drop(host);
        next_snapshot(self.0.clone());
    }
}

/// Start the next queued snapshot, if there is one and none is running.
fn next_snapshot(handle: Rc<RefCell<Host>>) {
    let job = {
        let mut host = handle.borrow_mut();
        if host.snapshot_running.is_some() {
            return;
        }
        let Some(job) = host.snapshots.pop_front() else {
            return;
        };
        host.snapshot_running = Some(job.id);
        job
    };
    let weak = Rc::downgrade(&handle);
    let SnapshotJob {
        id,
        full_page,
        limits,
        done,
    } = job;
    let done: SnapshotDone = Box::new(move |result| {
        done(result);
        if let Some(handle) = weak.upgrade() {
            let finished = {
                let mut host = handle.borrow_mut();
                let current = host.snapshot_running == Some(id);
                if current {
                    host.snapshot_running = None;
                }
                current
            };
            if finished {
                next_snapshot(handle);
            }
        }
    });
    capture(handle, full_page, limits, done);
}

/// One snapshot (see [`NativeDesign::snapshot`]). `done` is never called
/// with the host borrowed.
fn capture(
    handle: Rc<RefCell<Host>>,
    full_page: bool,
    limits: model::SnapshotLimits,
    done: SnapshotDone,
) {
    let host = handle.borrow();
    let unready = if !host.shown {
        Some("No design has loaded yet.")
    } else {
        let frame = host.view.frame();
        (frame.size.width < 1.0 || frame.size.height < 1.0).then_some("The design has no size yet.")
    };
    if let Some(error) = unready {
        drop(host);
        done(Err(error.into()));
        return;
    }
    let frame = host.view.frame();
    if !full_page {
        let configuration = unsafe { WKSnapshotConfiguration::new(host.view.mtm()) };
        host.scale_snapshot(&configuration, frame.size.width, frame.size.height, limits);
        let view = host.view.clone();
        let visible = host.waits_for_screen();
        drop(host);
        take_snapshot(&view, Some(&configuration), visible, done);
        return;
    }
    let weak = Rc::downgrade(&handle);
    host.evaluate(
        "__halterioDesign.metrics()",
        Some(Box::new(move |result| {
            let Some(handle) = weak.upgrade() else {
                done(Err("The design view closed.".into()));
                return;
            };
            let metrics = result
                .ok()
                .flatten()
                .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
            let host = handle.borrow();
            let saved = host.view.frame();
            // A picture of a page never shows more than this, so a longer
            // page isn't scaled down to fit what's cut off anyway.
            let tallest = if host.offscreen {
                f64::from(model::PAGE_MAX_HEIGHT).max(saved.size.height)
            } else {
                MAX_SNAPSHOT_HEIGHT
            };
            let height = metrics
                .as_ref()
                .and_then(|m| m["height"].as_f64())
                .map(|h| (h * host.zoom).clamp(saved.size.height, tallest))
                .unwrap_or(saved.size.height);
            let scroll = metrics
                .as_ref()
                .and_then(|m| Some((m["scrollX"].as_f64()?, m["scrollY"].as_f64()?)));
            host.capturing.set(true);
            // Grow downwards: keep the top edge where it is.
            let top = saved.origin.y + saved.size.height;
            let tall = NSRect::new(
                NSPoint::new(
                    saved.origin.x,
                    if host.parent.isFlipped() {
                        saved.origin.y
                    } else {
                        top - height
                    },
                ),
                NSSize::new(saved.size.width, height),
            );
            host.view.setFrame(tall);
            let configuration = unsafe { WKSnapshotConfiguration::new(host.view.mtm()) };
            unsafe {
                configuration.setRect(NSRect::new(
                    NSPoint::new(0.0, 0.0),
                    NSSize::new(saved.size.width, height),
                ));
            }
            host.scale_snapshot(&configuration, saved.size.width, height, limits);
            let view = host.view.clone();
            let visible = host.waits_for_screen();
            drop(host);
            let restore = Rc::downgrade(&handle);
            take_snapshot(
                &view,
                Some(&configuration),
                visible,
                Box::new(move |result| {
                    if let Some(handle) = restore.upgrade()
                        && handle.borrow().capturing.get()
                    {
                        let mut host = handle.borrow_mut();
                        host.view.setFrame(saved);
                        host.capturing.set(false);
                        // Syncs skipped while the view was tall: have the
                        // next one place it again from the pane's bounds.
                        host.bounds = None;
                        if let Some((x, y)) = scroll {
                            host.evaluate(
                                &format!("__halterioDesign.restoreScroll({x}, {y})"),
                                None,
                            );
                        }
                    }
                    done(result);
                }),
            );
        })),
    );
}

impl NativeDesign {
    /// A PDF of the whole page (`createPDF`, macOS 11+): one page as tall as
    /// the document, at its CSS size.
    pub fn pdf(&self, done: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {
        let host = self.0.borrow();
        if !host.shown {
            done(Err("No design has loaded yet.".into()));
            return;
        }
        let done = RefCell::new(Some(done));
        let block = block2::RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
            let Some(done) = done.borrow_mut().take() else {
                return;
            };
            done(match unsafe { data.as_ref() } {
                Some(data) if data.length() > 0 => Ok(data.to_vec()),
                _ => Err(unsafe { error.as_ref() }
                    .map(|error| error.localizedDescription().to_string())
                    .unwrap_or_else(|| "The PDF couldn’t be made.".into())),
            });
        });
        unsafe {
            host.view
                .createPDFWithConfiguration_completionHandler(None, &block);
        }
    }

    /// Lay the page out at `width`×`height` CSS px, unzoomed, while the
    /// view isn't on screen, so it can be rendered for an agent. The view
    /// stays hidden; `takeSnapshot` paints the page itself, which a hidden
    /// view in the window still does. The next on-screen sync puts it back.
    pub fn stage_offscreen(&self, width: f64, height: f64) {
        let mut host = self.0.borrow_mut();
        if host.presentation != Presentation::Hidden {
            return;
        }
        host.bounds = None;
        host.visible_bounds = None;
        if (host.zoom - 1.0).abs() > 1e-6 {
            host.zoom = 1.0;
            unsafe { host.view.setPageZoom(1.0) };
        }
        let size = NSSize::new(width.max(1.0), height.max(1.0));
        if host.offscreen {
            if let Some(window) = host.view.window() {
                window.setContentSize(size);
            }
            host.clip.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        }
        host.view.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));
        host.update_visibility();
    }

    /// Outline the element `selector` names and hold the outline there
    /// (comment mode's open box); `None` lets it follow the pointer again.
    pub fn highlight(&self, selector: Option<&str>) {
        let argument = selector
            .and_then(|selector| serde_json::to_string(selector).ok())
            .unwrap_or_else(|| "null".into());
        self.0
            .borrow()
            .evaluate(&format!("__halterioDesign.highlight({argument})"), None);
    }

    /// Hand the keyboard back to GPUI (a comment box over the page needs it).
    pub fn release_focus(&self) {
        let host = self.0.borrow();
        if has_focus(&host.view)
            && let Some(window) = host.view.window()
        {
            window.makeFirstResponder(Some(&host.parent));
        }
    }
}

fn scroll_of(json: &str) -> Option<(f64, f64)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    Some((value["scrollX"].as_f64()?, value["scrollY"].as_f64()?))
}

fn take_snapshot(
    view: &WKWebView,
    configuration: Option<&WKSnapshotConfiguration>,
    visible: bool,
    done: SnapshotDone,
) {
    let configuration = configuration
        .map(|c| c.retain())
        .unwrap_or_else(|| unsafe { WKSnapshotConfiguration::new(view.mtm()) });
    // A hidden view may never "update the screen"; don't wait for it then.
    unsafe { configuration.setAfterScreenUpdates(visible) };
    let done = RefCell::new(Some(done));
    let block = block2::RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let Some(done) = done.borrow_mut().take() else {
            return;
        };
        let result = match unsafe { image.as_ref() } {
            Some(image) => Ok(RawSnapshot(image.retain())),
            None => Err(unsafe { error.as_ref() }
                .map(|error| error.localizedDescription().to_string())
                .unwrap_or_else(|| "The snapshot failed.".into())),
        };
        done(result);
    });
    unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&configuration), &block) };
}

fn png_of(image: &NSImage) -> Result<Vec<u8>, String> {
    let tiff = image
        .TIFFRepresentation()
        .ok_or("The snapshot was empty.")?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff).ok_or("The snapshot couldn’t be read.")?;
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or("The snapshot couldn’t be encoded.")?;
    Ok(png.to_vec())
}

fn has_focus(view: &NSView) -> bool {
    view.window()
        .and_then(|w| w.firstResponder())
        .and_then(|r| r.downcast::<NSView>().ok())
        .is_some_and(|v| v.isDescendantOf(view))
}

type Completion = Box<dyn FnOnce(Result<Option<String>, String>)>;

impl Host {
    /// The next navigation is the host's own, and a new process may run it.
    fn expect_load(&self) {
        self._navigation.ivars().host_load.set(true);
        self.killed.set(false);
    }

    fn reload_view(&self) {
        self.expect_load();
        unsafe { self.view.reload() };
    }

    /// Whether a snapshot waits for the next screen update. A hidden view
    /// may never have one, and the renderer's window has no screen to wait
    /// for on a machine that isn't drawing.
    fn waits_for_screen(&self) -> bool {
        !self.clip.isHidden() && !self.offscreen
    }

    /// `SIGKILL` the view's own web process: the only thing that stops a
    /// spinning page (`_close` and `_killWebContentProcess` don't, §4.2). A
    /// view with a data store of its own has a process of its own, so this
    /// can't reach another page. `page_host_ready` refuses pages if the
    /// selector goes; a design without it just keeps today's behaviour.
    fn kill(&self) {
        if self.killed.get() {
            return;
        }
        let spi = objc2::sel!(_webProcessIdentifier);
        let available: bool = unsafe { msg_send![&*self.view, respondsToSelector: spi] };
        if !available {
            tracing::warn!("web process not killed: _webProcessIdentifier is gone");
            return;
        }
        let pid: libc::pid_t = unsafe { msg_send![&*self.view, _webProcessIdentifier] };
        // 0 and below are process groups, and 0 is what a view with no
        // process reports.
        if pid > 0
            && pid != std::process::id() as libc::pid_t
            && unsafe { libc::kill(pid, libc::SIGKILL) } == 0
        {
            self.killed.set(true);
        }
    }

    /// Draw `width`×`height` view points at the page's CSS scale (undoing
    /// the pane's zoom), within `limits` pixels.
    fn scale_snapshot(
        &self,
        configuration: &WKSnapshotConfiguration,
        width: f64,
        height: f64,
        limits: model::SnapshotLimits,
    ) {
        let backing = self
            .view
            .window()
            .map(|window| window.backingScaleFactor())
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .unwrap_or(2.0);
        // The renderer's window is on no screen of the app window's.
        let wanted = self.render_scale.unwrap_or(backing);
        let zoom = if self.zoom > 0.0 { self.zoom } else { 1.0 };
        let (css_width, css_height) = (width / zoom, height / zoom);
        let fit = limits.fit(css_width * wanted, css_height * wanted);
        // Points: the image is this many points wide, at the backing scale.
        let points = (css_width * fit * wanted / backing).max(1.0);
        unsafe { configuration.setSnapshotWidth(Some(&NSNumber::new_f64(points))) };
    }

    /// Run `script` in the helper's private world; string results only.
    fn evaluate(&self, script: &str, completion: Option<Completion>) {
        let completion = RefCell::new(completion);
        let block = block2::RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            let Some(completion) = completion.borrow_mut().take() else {
                return;
            };
            if let Some(error) = unsafe { error.as_ref() } {
                completion(Err(error.localizedDescription().to_string()));
                return;
            }
            let text = unsafe { value.as_ref() }
                .and_then(|value| value.downcast_ref::<NSString>())
                .map(|text| text.to_string());
            completion(Ok(text));
        });
        unsafe {
            self.view
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &ns(script),
                    None,
                    &self.world,
                    Some(&block),
                );
        }
    }

    fn set_mode(&self, mode: model::DesignMode) {
        self.evaluate(
            &format!("__halterioDesign.setMode(\"{}\")", mode.as_js()),
            None,
        );
    }

    /// Place the view: `web` is where the page shows (the viewport preset's
    /// width, centred, in window points), `mask` GPUI's paint mask, `zoom`
    /// the page zoom that makes the layout width the preset's.
    pub fn sync(
        &mut self,
        web: Bounds<Pixels>,
        mask: Bounds<Pixels>,
        dragging: bool,
        resize_inset: Pixels,
        zoom: f64,
    ) {
        self.clip
            .ivars()
            .dragging
            .set(dragging || self.presentation == Presentation::Passthrough);
        self.clip
            .ivars()
            .resize_inset
            .set(f64::from(f32::from(resize_inset)));
        let zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
        if (self.zoom - zoom).abs() > 1e-6 {
            self.zoom = zoom;
            unsafe { self.view.setPageZoom(zoom) };
        }
        let visible = web.intersect(&mask);
        if !self.capturing.get()
            && (self.bounds != Some(web) || self.visible_bounds != Some(visible))
        {
            self.bounds = Some(web);
            self.visible_bounds = Some(visible);
            let flipped = self.parent.isFlipped();
            let parent_height = self.parent.bounds().size.height;
            let to_native = |b: Bounds<Pixels>| {
                let x = f64::from(f32::from(b.origin.x));
                let y = f64::from(f32::from(b.origin.y));
                let width = f64::from(f32::from(b.size.width)).max(0.);
                let height = f64::from(f32::from(b.size.height)).max(0.);
                let y = if flipped {
                    y
                } else {
                    parent_height - y - height
                };
                NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
            };
            let actions_disabled: bool = unsafe {
                let previous = msg_send![class!(CATransaction), disableActions];
                let _: () = msg_send![class!(CATransaction), setDisableActions: true];
                previous
            };
            // The clip stays put; only its mask moves (see browser/macos.rs).
            self.clip.setFrame(self.parent.bounds());
            let region = to_native(visible);
            self.clip.ivars().region.set(region);
            unsafe {
                let _: () = msg_send![&*self.clip_mask, setFrame: region];
            }
            self.view.setFrame(to_native(web));
            unsafe {
                let _: () = msg_send![class!(CATransaction), setDisableActions: actions_disabled];
            }
        }
        self.update_visibility();
    }

    fn update_visibility(&mut self) {
        // Never presented: shown for as long as it exists, so the page runs.
        if self.offscreen {
            self.clip.setHidden(self.hide_offscreen);
            return;
        }
        let visible = self.presentation != Presentation::Hidden
            && self.shown
            && !self.failed
            && self
                .visible_bounds
                .is_some_and(|b| f32::from(b.size.width) > 0. && f32::from(b.size.height) > 0.);
        if (!visible || self.presentation == Presentation::Passthrough)
            && has_focus(&self.view)
            && let Some(window) = self.view.window()
        {
            window.makeFirstResponder(Some(&self.parent));
        }
        if self.clip.isHidden() == visible {
            self.clip.setHidden(!visible);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if self.page {
            self.kill();
        }
        if has_focus(&self.view)
            && let Some(window) = self.view.window()
        {
            window.makeFirstResponder(Some(&self.parent));
        }
        self.scheme.ivars().tasks.borrow_mut().clear();
        unsafe {
            self.view.stopLoading();
            self.view.setNavigationDelegate(None);
            self.controller.removeAllScriptMessageHandlers();
            self.controller.removeAllUserScripts();
        }
        self.view.removeFromSuperview();
        self.clip.removeFromSuperview();
    }
}

#[cfg(feature = "html-page-fixture")]
impl NativeDesign {
    /// The view's web process, once it has one.
    pub fn fixture_web_process(&self) -> Option<i64> {
        let host = self.0.borrow();
        let pid: libc::pid_t = unsafe { msg_send![&*host.view, _webProcessIdentifier] };
        (pid > 0).then_some(i64::from(pid))
    }

    pub fn fixture_link_preview(&self) -> bool {
        unsafe { self.0.borrow().view.allowsLinkPreview() }
    }

    /// A left click in the view's corner, sent to it directly: a gesture.
    pub fn fixture_left_click(&self) {
        let host = self.0.borrow();
        let Some(window) = host.view.window() else {
            return;
        };
        for kind in [
            objc2_app_kit::NSEventType::LeftMouseDown,
            objc2_app_kit::NSEventType::LeftMouseUp,
        ] {
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                NSPoint::new(10.0, 10.0),
                objc2_app_kit::NSEventModifierFlags::empty(),
                0.0,
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            );
            if let Some(event) = event {
                if kind == objc2_app_kit::NSEventType::LeftMouseDown {
                    host.view.mouseDown(&event);
                } else {
                    host.view.mouseUp(&event);
                }
            }
        }
    }

    /// A right click in the view's corner, sent to it directly.
    pub fn fixture_right_click(&self) {
        let host = self.0.borrow();
        let Some(window) = host.view.window() else {
            return;
        };
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            objc2_app_kit::NSEventType::RightMouseDown,
            NSPoint::new(10.0, 10.0),
            objc2_app_kit::NSEventModifierFlags::empty(),
            0.0,
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        );
        if let Some(event) = event {
            host.view.rightMouseDown(&event);
        }
    }
}

#[cfg(feature = "design-fixture")]
impl NativeDesign {
    pub fn fixture_eval(&self, script: &str) {
        self.0.borrow().evaluate(script, None);
    }

    /// Run `script` in the helper's world and send its string result on as
    /// a helper message, the way the helper's own `pick` arrives.
    pub fn fixture_message(&self, script: &str, tx: Sender) {
        self.0.borrow().evaluate(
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
