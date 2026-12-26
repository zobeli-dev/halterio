//! Pure Design-surface logic: the `halterio-design://` URL grammar, the
//! navigation policy, viewport math, the helper's message set and the
//! `DesignReport` payloads. No native handles, so it builds and tests on
//! every platform (docs/design/design-canvas.md §2, §3).

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The custom scheme designs load from: `halterio-design://<chatId>/<path>`.
pub const SCHEME: &str = "halterio-design";
/// The private `WKContentWorld` the helper script and its handler live in.
pub const WORLD_NAME: &str = "halterio-design";
/// `window.webkit.messageHandlers.<name>` inside [`WORLD_NAME`] only.
pub const HANDLER_NAME: &str = "halterioDesign";
/// Windows: the DevTools binding bound to [`WORLD_NAME`] contexts only,
/// WebView2's stand-in for [`HANDLER_NAME`].
pub const BINDING_NAME: &str = "__halterioDesignPost";
/// Larger helper messages are dropped (§3).
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Where designs live in a checkout.
pub const DESIGNS_DIR: &str = "designs";

// ---- URLs -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlError {
    BadChat,
    BadPath,
    NotDesign,
    OtherChat,
}

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadChat => "invalid chat id",
            Self::BadPath => "invalid design path",
            Self::NotDesign => "not a halterio-design URL",
            Self::OtherChat => "the URL belongs to another chat",
        })
    }
}

/// Chat ids become the URL's host, so they're held to a host-safe alphabet.
pub fn valid_chat_id(chat_id: &str) -> bool {
    (1..=128).contains(&chat_id.len())
        && chat_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A checkout-relative path: no root, no `.`/`..`/empty segments, no
/// backslashes or control characters. The engine normalises again.
pub fn valid_relative_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn encode_segment(segment: &str, out: &mut String) {
    for byte in segment.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
}

fn decode_percent(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `halterio-design://<chatId>/<percent-encoded path>`.
pub fn design_url(chat_id: &str, path: &str) -> Result<String, UrlError> {
    if !valid_chat_id(chat_id) {
        return Err(UrlError::BadChat);
    }
    if !valid_relative_path(path) {
        return Err(UrlError::BadPath);
    }
    let mut url = format!("{SCHEME}://{chat_id}");
    for segment in path.split('/') {
        url.push('/');
        encode_segment(segment, &mut url);
    }
    Ok(url)
}

/// The checkout-relative path a design URL names, if it is one of
/// `chat_id`'s. Query and fragment are ignored (anchors, cache busters).
pub fn parse_design_url(url: &str, chat_id: &str) -> Result<String, UrlError> {
    let parsed = url::Url::parse(url).map_err(|_| UrlError::NotDesign)?;
    if parsed.scheme() != SCHEME {
        return Err(UrlError::NotDesign);
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return Err(UrlError::NotDesign);
    }
    // WebKit may lowercase the host; the chat's own id is what's used after.
    let host = parsed.host_str().ok_or(UrlError::NotDesign)?;
    if !host.eq_ignore_ascii_case(chat_id) {
        return Err(UrlError::OtherChat);
    }
    let path =
        decode_percent(parsed.path().strip_prefix('/').unwrap_or("")).ok_or(UrlError::BadPath)?;
    if !valid_relative_path(&path) {
        return Err(UrlError::BadPath);
    }
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavDecision {
    Allow,
    /// Cancel, and open this `http(s)` link in the user's browser.
    OpenExternal(String),
    Cancel,
}

/// Top-level navigation stays within the chat's designs; clicked `http(s)`
/// links go to the system browser; everything else (`halterio:`, `file:`,
/// `javascript:`, other chats) is refused. Frames may also embed `https`
/// and `about:` documents. `top_level` includes new-window requests.
pub fn navigation_decision(
    url: &str,
    chat_id: &str,
    top_level: bool,
    link_activated: bool,
) -> NavDecision {
    if parse_design_url(url, chat_id).is_ok() {
        return NavDecision::Allow;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return NavDecision::Cancel;
    };
    let scheme = parsed.scheme();
    if top_level {
        if link_activated && matches!(scheme, "http" | "https") && parsed.host_str().is_some() {
            return NavDecision::OpenExternal(parsed.to_string());
        }
        return NavDecision::Cancel;
    }
    match scheme {
        "https" => NavDecision::Allow,
        "about" if matches!(parsed.path(), "blank" | "srcdoc") => NavDecision::Allow,
        _ => NavDecision::Cancel,
    }
}

/// What a committed main-frame URL shows: one of the chat's design files,
/// another file of the chat's (an asset, a text file: shown, but not a
/// design to edit), or something else entirely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommittedPage {
    Design(String),
    OffDesign(String),
    Foreign,
}

/// Classify the URL the view committed to (WebKit's `didCommitNavigation`):
/// the document actually loaded, unlike the helper's `loaded.path`, which a
/// page can change with `history.pushState`.
pub fn committed_page(url: &str, chat_id: &str) -> CommittedPage {
    match parse_design_url(url, chat_id) {
        Ok(path) if is_design_file(&path) => CommittedPage::Design(path),
        Ok(path) => CommittedPage::OffDesign(path),
        Err(_) => CommittedPage::Foreign,
    }
}

/// A path the Design view may load: under `designs/`, no segment starting
/// with a dot. The engine enforces the same rule (`ReadDesignAsset`); this
/// answers such requests with a 404 without asking it.
pub fn is_servable_path(path: &str) -> bool {
    valid_relative_path(path) && path.starts_with("designs/") && !has_hidden_segment(path)
}

/// Any segment starts with a dot (`.git`, `.env`, temp files).
pub fn has_hidden_segment(path: &str) -> bool {
    path.split('/').any(|segment| segment.starts_with('.'))
}

/// `designs/**/*.html` (and `.htm`), checkout-relative.
pub fn is_design_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    valid_relative_path(path)
        && lower.starts_with("designs/")
        && (lower.ends_with(".html") || lower.ends_with(".htm"))
        && !path.split('/').any(|segment| segment.starts_with('.'))
}

/// The design files among `paths`, sorted and deduplicated.
pub fn filter_designs<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut designs: Vec<String> = paths
        .into_iter()
        .filter(|path| is_design_file(path))
        .map(str::to_owned)
        .collect();
    designs.sort_by_key(|path| path.to_ascii_lowercase());
    designs.dedup();
    designs
}

/// Where the Design surface writes PNG and PDF exports.
pub const EXPORTS_DIR: &str = "designs/exports";

fn is_export(path: &str) -> bool {
    path == EXPORTS_DIR || path.starts_with("designs/exports/")
}

/// Whether a changed path should reload the open design: the file itself or
/// anything under `designs/` (shared CSS, assets) but the exports and the
/// project canvas's `designs/canvas.json`, which isn't part of any page.
/// Hidden paths (a segment starting with a dot: temp files, `.DS_Store`)
/// never count; the view can't load them anyway.
pub fn change_reloads(changed: &str, open: Option<&str>) -> bool {
    if has_hidden_segment(changed) {
        return false;
    }
    open == Some(changed)
        || ((changed.starts_with("designs/") || changed == DESIGNS_DIR)
            && !is_export(changed)
            && changed != super::canvas_model::CANVAS_PATH)
}

/// Whether a change can add or remove designs from the picker.
pub fn change_relists(changed: &str) -> bool {
    if has_hidden_segment(changed) {
        return false;
    }
    changed == DESIGNS_DIR
        || is_design_file(changed)
        || (changed.starts_with("designs/")
            && !is_export(changed)
            && !changed.rsplit('/').next().unwrap_or("").contains('.'))
}

/// The `Content-Security-Policy` the scheme handler sends with documents
/// (HTML, and SVG, which can be navigated to and run scripts). Fonts,
/// styles, images, media, frames and scripts may come from the design's
/// own files, `https`, `data:` and `blob:`, inline included, so CDN fonts
/// and libraries keep working. `connect-src 'self'` keeps `fetch`, XHR,
/// WebSockets, EventSource and beacons to the chat's own design files. It
/// doesn't stop a page putting what it read into an image or script URL,
/// which is why the engine serves only `designs/` (docs/design/design-canvas.md §3).
pub const DOCUMENT_CSP: &str = "default-src 'self' https: data: blob: 'unsafe-inline'; \
     script-src 'self' https: data: blob: 'unsafe-inline' 'unsafe-eval'; \
     style-src 'self' https: data: blob: 'unsafe-inline'; \
     font-src 'self' https: data: blob:; \
     img-src 'self' https: data: blob:; \
     media-src 'self' https: data: blob:; \
     connect-src 'self'; \
     form-action 'none'";

/// The CSP header for a response of `mime`, if it's a document.
pub fn csp_for(mime: &str) -> Option<&'static str> {
    let essence = mime.split(';').next().unwrap_or("").trim();
    (essence.eq_ignore_ascii_case("text/html") || essence.eq_ignore_ascii_case("image/svg+xml"))
        .then_some(DOCUMENT_CSP)
}

/// The `Content-Security-Policy` of an agent's inline page
/// (docs/design/inline-html.md §5). The opaque origin is what makes the rest
/// hold, so `allow-same-origin` must never appear here. `allow-popups` exists
/// only so `target=_blank` links reach the navigation policy; no window opens.
pub const PAGE_CSP: &str = "sandbox allow-scripts allow-popups; \
     default-src 'none'; \
     script-src 'unsafe-inline' 'unsafe-eval' blob:; \
     style-src 'unsafe-inline'; \
     img-src data: blob:; \
     font-src data:; \
     media-src data: blob:; \
     worker-src blob:; \
     connect-src 'none'; \
     frame-src 'none'; \
     object-src 'none'; \
     base-uri 'none'; \
     form-action 'none'";
/// The host of a page's URL. Not a boundary: the page's origin is opaque.
pub const PAGE_CHAT: &str = "html-page";
/// The one path a page's view serves.
pub const PAGE_PATH: &str = "designs/index.html";
/// The longest URL a page's navigation gets looked at. A script can click a
/// link with a huge `href` in a loop, and each is copied, parsed and written
/// out again on the UI thread with no gesture needed.
pub const PAGE_MAX_URL: usize = 8 * 1024;
/// A picture of a page is laid out at this height (CSS px) and measured once.
pub const PAGE_STAGE_HEIGHT: f32 = 800.0;
/// A picture of a page stops here (CSS px); the rest needs the live page.
pub const PAGE_MAX_HEIGHT: f32 = 1200.0;

/// The macOS major versions `html-page-fixture` has passed on, all of it. The
/// sandbox rests on private switches: `design::page_host_ready` says they
/// exist, and only the fixture says they work. So a new macOS shows the tile
/// until someone runs the fixture on it and adds it here.
pub const PAGES_PASSED_MACOS: &[u32] = &[26];
/// The WebKit trains `html-page-fixture` has passed on, all of it: the part of
/// `CFBundleVersion` before the first dot, which is `21624` for
/// `21624.5.1.11.3`. The fences are private WebKit behaviour, and WebKit changes
/// within a macOS through Safari updates, so the OS alone doesn't pin what was
/// measured, and `design::page_host_ready` only says the selectors exist. Run
/// the fixture on a train before adding it; an unknown one shows the tile.
pub const PAGES_PASSED_WEBKIT: &[&str] = &["21624"];

/// Whether a layer of a page's sandbox is in place. It always is, except in
/// the fixture, which takes layers out through `HALTERIO_PAGE_WITHOUT` to show
/// what each one stops.
pub fn page_layer(name: &str) -> bool {
    #[cfg(feature = "html-page-fixture")]
    return !std::env::var("HALTERIO_PAGE_WITHOUT")
        .is_ok_and(|without| without.split(',').any(|layer| layer == name));
    #[cfg(not(feature = "html-page-fixture"))]
    {
        let _ = name;
        true
    }
}

/// The train in a `CFBundleVersion` like `21624.5.1.11.3`.
fn webkit_train(version: &str) -> Option<&str> {
    let train = version.trim().split('.').next()?;
    (!train.is_empty() && train.bytes().all(|byte| byte.is_ascii_digit())).then_some(train)
}

/// Whether this macOS and this WebKit have both passed the fixture.
fn fixture_passed(major: Option<u32>, webkit: Option<&str>) -> bool {
    major.is_some_and(|major| PAGES_PASSED_MACOS.contains(&major))
        && webkit
            .and_then(webkit_train)
            .is_some_and(|train| PAGES_PASSED_WEBKIT.contains(&train))
}

/// The major version in a product version like `26.6.2`.
fn product_major(version: &str) -> Option<u32> {
    version.trim().split('.').next()?.parse().ok()
}

/// This Mac's major version. `kern.osproductversion`, because
/// `NSProcessInfo` answers an old version to a binary linked against an old SDK.
#[cfg(target_os = "macos")]
fn macos_major() -> Option<u32> {
    let mut version = [0u8; 32];
    let mut length = version.len();
    let read = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            version.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    let version = version.get(..length)?;
    let end = version.iter().position(|byte| *byte == 0).unwrap_or(length);
    product_major(std::str::from_utf8(&version[..end]).ok()?)
}

#[cfg(not(target_os = "macos"))]
fn macos_major() -> Option<u32> {
    None
}

/// How a view treats its page. `Design` is today's behaviour, unchanged.
#[derive(Clone)]
pub enum ViewPolicy {
    Design,
    Page {
        /// Run in the private world at document start: the theme.
        world_script: Arc<str>,
        /// macOS only: host in the renderer's off-screen window.
        offscreen: bool,
    },
}

impl ViewPolicy {
    /// Whether this platform may run agent pages at all: only one that has
    /// passed `html-page-fixture`'s leak test (docs/design/inline-html.md §7).
    /// Elsewhere pages show a tile and no agent HTML runs.
    ///
    /// - macOS: only the majors in [`PAGES_PASSED_MACOS`] with a WebKit train in
    ///   [`PAGES_PASSED_WEBKIT`]. Add either by running the whole fixture on
    ///   it, control and layers included.
    /// - Linux: false. Besides the `linux-browser` job in ui-tests.yml, dispatched
    ///   by hand, passing `html-page-fixture` under xvfb, turning it on needs
    ///   what §7 lists: a dead proxy on the page's context, because WebKitGTK
    ///   has no `_allowedNetworkHosts` and CSP is skipped in UA shadow trees;
    ///   held by the app, as `design::fence` does (any process of this user can
    ///   take a port nobody holds); a height limit on page snapshots; the
    ///   sandbox working under bubblewrap; `load_allowed` in the helper's
    ///   navigation policy; a gate on the WebKitGTK version, as macOS has.
    /// - Windows: false until `html-page-fixture --capture` passes on Windows,
    ///   `disable_non_proxied_udp` against the STUN listener, closing the
    ///   controller on a spinning page, and `load_allowed` in particular, and
    ///   with a gate on the WebView2 runtime's version (§7).
    ///
    /// The fixture's feature opens every platform with a web view, because
    /// the fixture is how that evidence is made; no shipped build enables it.
    pub fn pages_supported() -> bool {
        if cfg!(feature = "html-page-fixture") {
            return cfg!(any(target_os = "macos", target_os = "linux", windows));
        }
        fixture_passed(macos_major(), super::webkit_version().as_deref())
    }

    /// The CSP header for a response of `mime`. Whatever a page's view
    /// serves gets [`PAGE_CSP`]; it only ever serves the page.
    pub fn csp_for(&self, mime: &str) -> Option<&'static str> {
        match self {
            Self::Design => csp_for(mime),
            Self::Page { .. } => page_layer("csp").then_some(PAGE_CSP),
        }
    }

    /// `Design`: `navigation_decision`. `Page`: only the page itself is
    /// allowed; a link-activated top-level or no-target `http(s)` URL is
    /// `OpenExternal`; everything else is `Cancel`, frames included.
    pub fn navigation(&self, url: &str, chat_id: &str, top_level: bool, link: bool) -> NavDecision {
        if matches!(self, Self::Design) {
            return navigation_decision(url, chat_id, top_level, link);
        }
        if !top_level || !self.url_fits(url.len()) {
            return NavDecision::Cancel;
        }
        if parse_design_url(url, chat_id).is_ok_and(|path| path == PAGE_PATH) {
            return NavDecision::Allow;
        }
        match url::Url::parse(url) {
            Ok(parsed)
                if link
                    && matches!(parsed.scheme(), "http" | "https")
                    && parsed.host_str().is_some() =>
            {
                NavDecision::OpenExternal(parsed.to_string())
            }
            _ => NavDecision::Cancel,
        }
    }
}

impl ViewPolicy {
    /// Whether a URL of this length is worth looking at, for a host to check
    /// before it copies one out of the web view.
    pub fn url_fits(&self, length: usize) -> bool {
        matches!(self, Self::Design) || length <= PAGE_MAX_URL
    }

    /// A page may be loaded when its host asks, which is once: a page that
    /// reloads itself forever costs a copy of the page on the UI thread each
    /// time. So an `Allow` from [`Self::navigation`] stands only for the host's
    /// own load or reload, or for a same-document navigation (`#anchor`).
    /// `reload` is a navigation of the reload type; `current` the page's URL.
    pub fn load_allowed(
        &self,
        url: &str,
        current: Option<&str>,
        reload: bool,
        host_asked: bool,
    ) -> bool {
        match self {
            Self::Design => true,
            Self::Page { .. } => host_asked || (!reload && same_document(url, current)),
        }
    }
}

/// Whether a request for `url` is the document a host's load was allowed to
/// fetch. A running page asks for `…?1`, `…?2` all the while, and none of
/// those may take the load out from under a Reload.
pub fn is_wanted_document(wanted: &str, url: &str) -> bool {
    let without_fragment = |url: &str| url.split('#').next().unwrap_or("").to_string();
    without_fragment(wanted) == without_fragment(url)
}

/// `url` is `current` with a fragment to go to: nothing is loaded.
fn same_document(url: &str, current: Option<&str>) -> bool {
    let (Ok(mut url), Some(Ok(mut current))) = (url::Url::parse(url), current.map(url::Url::parse))
    else {
        return false;
    };
    if url.fragment().is_none() {
        return false;
    }
    url.set_fragment(None);
    current.set_fragment(None);
    url == current
}

/// Page-world, at document start, in every frame: removes RTCPeerConnection,
/// webkitRTCPeerConnection, RTCDataChannel, RTCIceCandidate,
/// RTCSessionDescription, RTCRtpSender, RTCRtpReceiver, RTCRtpTransceiver.
/// A second layer under each platform's own switch: on macOS a STUN packet
/// got past the CSP, which doesn't cover WebRTC (§4.2). It also removes
/// speechSynthesis and SpeechSynthesisUtterance, the one route to sound that
/// needs no gesture: a row scrolling into view could talk.
pub const PAGE_WORLD_SCRIPT: &str = r#"(() => {
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel",
    "RTCIceCandidate", "RTCSessionDescription", "RTCRtpSender", "RTCRtpReceiver",
    "RTCRtpTransceiver", "speechSynthesis", "SpeechSynthesisUtterance"]) {
    try { delete window[name]; } catch (_) {}
    try {
      if (typeof window[name] !== "undefined") {
        Object.defineProperty(window, name, { value: undefined, configurable: false, writable: false });
      }
    } catch (_) {}
  }
})();"#;

/// Private world, before a snapshot: resolves after document.fonts.ready and
/// finish() on each animation, pausing those that throw. It then measures the
/// page and posts `settled` with its height, so nothing waits on a promise
/// through an API that differs per platform.
pub const PAGE_SETTLE_SCRIPT: &str = r#"void (async () => {
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));
  try {
    await Promise.race([document.fonts.ready, wait(1000)]);
    for (const animation of document.getAnimations()) {
      try { animation.finish(); } catch (_) {
        try { animation.pause(); } catch (_) {}
      }
    }
    await wait(50);
  } catch (_) {}
  let height = 0;
  try {
    const root = document.documentElement;
    const body = document.body;
    // The root's scroll height is never under the viewport's, so a page
    // shorter than the stage is measured by what's in it. Absolute content
    // doesn't make its parent taller, which is why elements are walked.
    height = root.scrollHeight;
    if (height <= window.innerHeight) {
      height = root.getBoundingClientRect().height;
      const elements = body ? body.getElementsByTagName("*") : [];
      for (let i = 0; i < elements.length && i < 20000; i++) {
        height = Math.max(height, elements[i].getBoundingClientRect().bottom + window.scrollY);
      }
    }
  } catch (_) {}
  __halterioDesign.post({ type: "settled", height: Math.ceil(height) || 0 });
})()"#;

/// Scheme requests one design view has in flight at once; the rest wait.
pub const MAX_ASSET_REQUESTS: usize = 6;

/// A user gesture (pointer or key) in the page counts this long for opening
/// a link in the system browser.
pub const GESTURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);
/// At most one link opens in the system browser per this long.
pub const EXTERNAL_OPEN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether an `http(s)` link the page navigated to may open in the system
/// browser: only from a view on screen, right after the user pressed a key
/// or the pointer in it (a script's `a.click()` also counts as a link
/// activation in WebKit), and not more than once per
/// [`EXTERNAL_OPEN_INTERVAL`].
pub fn may_open_external(
    presented: bool,
    since_gesture: Option<std::time::Duration>,
    since_last_open: Option<std::time::Duration>,
) -> bool {
    presented
        && since_gesture.is_some_and(|age| age <= GESTURE_WINDOW)
        && since_last_open.is_none_or(|age| age >= EXTERNAL_OPEN_INTERVAL)
}

/// Queued `DesignReport`s are capped: past this, the oldest console and
/// error entries go first.
pub const MAX_QUEUED_REPORTS: usize = 256;

/// Queue a `DesignReport`'s params, keeping at most `cap`: when full, the
/// oldest console or error entry is dropped (or the new one, if it's one
/// and none is queued). `loaded` and `selection` are never dropped.
pub fn queue_report<T>(
    queue: &mut std::collections::VecDeque<(T, serde_json::Value)>,
    item: (T, serde_json::Value),
    cap: usize,
) {
    let droppable =
        |params: &serde_json::Value| matches!(params["kind"].as_str(), Some("console" | "error"));
    if queue.len() >= cap {
        match queue.iter().position(|(_, params)| droppable(params)) {
            Some(ix) => {
                queue.remove(ix);
            }
            None if droppable(&item.1) => return,
            None => {}
        }
    }
    queue.push_back(item);
}

/// `designs/marketing/landing.html` → `marketing/landing`.
pub fn design_label(path: &str) -> String {
    let rest = path.strip_prefix("designs/").unwrap_or(path);
    let stem = rest
        .strip_suffix(".html")
        .or_else(|| rest.strip_suffix(".htm"))
        .unwrap_or(rest);
    stem.to_string()
}

/// A content type for a design asset by extension (fixture source; the
/// engine answers `ReadDesignAsset` with its own).
pub fn mime_for_path(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" | "md" => "text/plain; charset=utf-8",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// How many pages a PDF has, by its `/Type /Page` objects (not `/Pages`).
/// Enough for the PDFs the Design view prints, which aren't compressed
/// object streams.
pub fn pdf_page_count(pdf: &[u8]) -> usize {
    let mut count = 0;
    let mut rest = pdf;
    while let Some(at) = rest.windows(5).position(|w| w == b"/Type") {
        rest = &rest[at + 5..];
        let skipped = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        let after = &rest[skipped..];
        if after.starts_with(b"/Page") && !after[5..].first().is_some_and(u8::is_ascii_alphanumeric)
        {
            count += 1;
        }
    }
    count
}

/// Print lays a page out a little differently from the screen, so a PDF
/// meant to be one page as tall as the document may spill onto a second.
/// The next try's page height, or `None` after enough tries.
pub fn taller_pdf_page(height: f64, attempt: u32) -> Option<f64> {
    (attempt < 3).then(|| (height * 1.1 + 64.0).ceil())
}

/// A one-page PDF of an image, `width`×`height` points: the fallback when a
/// platform can't print a page to PDF (the image is a full-page snapshot).
pub fn image_pdf(png: &[u8], width: f64, height: f64) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?
        .to_rgb8();
    let (pixels_wide, pixels_high) = image.dimensions();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
        .encode_image(&image)
        .map_err(|error| error.to_string())?;
    let (width, height) = (width.max(1.0), height.max(1.0));
    let content = format!("q {width:.2} 0 0 {height:.2} 0 0 cm /Im0 Do Q");
    let mut pdf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |pdf: &mut Vec<u8>, body: &[u8]| {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };
    object(&mut pdf, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut pdf, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    object(
        &mut pdf,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width:.2} {height:.2}] \
             /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        )
        .as_bytes(),
    );
    let mut image_object = format!(
        "<< /Type /XObject /Subtype /Image /Width {pixels_wide} /Height {pixels_high} \
         /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
        jpeg.len()
    )
    .into_bytes();
    image_object.extend_from_slice(&jpeg);
    image_object.extend_from_slice(b"\nendstream");
    object(&mut pdf, &image_object);
    object(
        &mut pdf,
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .as_bytes(),
    );
    let xref = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for offset in &offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    Ok(pdf)
}

/// Scale a snapshot down to `width`×`height` pixels (only ever down).
pub fn scale_png(png: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let Some((current_width, current_height)) = png_dimensions(&png) else {
        return Err("The snapshot isn't a PNG.".into());
    };
    if width == 0
        || height == 0
        || (current_width.abs_diff(width) <= 1 && current_height.abs_diff(height) <= 1)
        || width > current_width
    {
        return Ok(png);
    }
    let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    let scaled = image.resize_exact(width, height, image::imageops::FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    scaled
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(out.into_inner())
}

/// A PNG's pixel size from its IHDR chunk.
pub fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    if png.len() < 24 || png[..8] != SIGNATURE || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((width, height))
}

// ---- viewport ---------------------------------------------------------------

/// The layout width a design is shown at. The wire form (the engine's
/// `viewport`) is `fit|desktop|tablet|mobile` or a CSS pixel width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Viewport {
    #[default]
    Fit,
    Desktop,
    Tablet,
    Mobile,
    Width(u32),
}

impl Viewport {
    pub const PRESETS: [Viewport; 4] = [Self::Fit, Self::Desktop, Self::Tablet, Self::Mobile];
    pub const MIN_WIDTH: u32 = 240;
    pub const MAX_WIDTH: u32 = 3840;

    /// CSS pixels; `None` follows the pane.
    pub fn width(self) -> Option<f32> {
        match self {
            Self::Fit => None,
            Self::Desktop => Some(1440.0),
            Self::Tablet => Some(834.0),
            Self::Mobile => Some(390.0),
            Self::Width(width) => Some(width as f32),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Fit => "Fit".into(),
            other => format!("{}", other.width().unwrap_or_default() as u32),
        }
    }

    pub fn description(self) -> String {
        match self {
            Self::Fit => "Fit to pane".into(),
            Self::Desktop => "Desktop · 1440 px".into(),
            Self::Tablet => "Tablet · 834 px".into(),
            Self::Mobile => "Mobile · 390 px".into(),
            Self::Width(width) => format!("{width} px"),
        }
    }

    pub fn from_wire(value: &serde_json::Value) -> Option<Self> {
        let width = match value {
            serde_json::Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                "fit" => return Some(Self::Fit),
                "desktop" => return Some(Self::Desktop),
                "tablet" => return Some(Self::Tablet),
                "mobile" => return Some(Self::Mobile),
                other => other.trim_end_matches("px").parse::<f64>().ok()?,
            },
            serde_json::Value::Number(number) => number.as_f64()?,
            _ => return None,
        };
        let range = f64::from(Self::MIN_WIDTH)..=f64::from(Self::MAX_WIDTH);
        range.contains(&width).then(|| match width.round() as u32 {
            1440 => Self::Desktop,
            834 => Self::Tablet,
            390 => Self::Mobile,
            other => Self::Width(other),
        })
    }

    pub fn to_wire(self) -> serde_json::Value {
        match self {
            Self::Fit => "fit".into(),
            Self::Desktop => "desktop".into(),
            Self::Tablet => "tablet".into(),
            Self::Mobile => "mobile".into(),
            Self::Width(width) => width.into(),
        }
    }
}

/// How the web view sits in a pane of `pane_width` points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportLayout {
    /// The web view's width in points, centred in the pane.
    pub width: f32,
    /// `WKWebView.pageZoom`: the layout width is `width / zoom`.
    pub zoom: f64,
}

/// A preset wider than the pane is scaled down to fit (`pageZoom` = pane
/// width / preset width), so media queries see the preset. A narrower one
/// is shown at 1:1, centred, instead of being blown up.
pub fn viewport_layout(pane_width: f32, viewport: Viewport) -> ViewportLayout {
    let pane = if pane_width.is_finite() {
        pane_width.max(0.0)
    } else {
        0.0
    };
    match viewport.width() {
        None => ViewportLayout {
            width: pane,
            zoom: 1.0,
        },
        Some(preset) if pane >= preset => ViewportLayout {
            width: preset,
            zoom: 1.0,
        },
        Some(preset) => ViewportLayout {
            width: pane,
            zoom: (f64::from(pane) / f64::from(preset)).max(0.05),
        },
    }
}

/// The page size, in CSS px, a design is laid out at when it's rendered off
/// screen (an agent's screenshot of a chat whose pane isn't showing): the
/// preset's width with a typical screen height for it. `Fit` follows the
/// pane's last on-screen size, `last`, when there is one.
pub fn offscreen_size(viewport: Viewport, last: Option<(f32, f32)>) -> (f32, f32) {
    let usable = |(width, height): (f32, f32)| {
        (width.is_finite() && height.is_finite() && width >= 240.0 && height >= 200.0)
            .then_some((width.min(3840.0), height.min(4000.0)))
    };
    match viewport {
        Viewport::Fit => last.and_then(usable).unwrap_or((1280.0, 800.0)),
        Viewport::Desktop => (1440.0, 900.0),
        Viewport::Tablet => (834.0, 1194.0),
        Viewport::Mobile => (390.0, 844.0),
        Viewport::Width(width) => {
            let width = width.clamp(Viewport::MIN_WIDTH, Viewport::MAX_WIDTH) as f32;
            (width, (width * 0.625).clamp(640.0, 1200.0))
        }
    }
}

/// The most pixels a snapshot may have in each direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapshotLimits {
    pub max_width: f64,
    pub max_height: f64,
}

impl SnapshotLimits {
    /// What an agent gets back: 2000 px on the long side of a viewport shot.
    pub const VIEWPORT: Self = Self {
        max_width: 2000.0,
        max_height: 2000.0,
    };
    /// A full page keeps its width cap and may run to 8000 px tall.
    pub const FULL_PAGE: Self = Self {
        max_width: 2000.0,
        max_height: 8000.0,
    };

    pub fn for_capture(full_page: bool) -> Self {
        if full_page {
            Self::FULL_PAGE
        } else {
            Self::VIEWPORT
        }
    }

    /// The scale (≤ 1) that fits `width`×`height` pixels inside the limits.
    pub fn fit(self, width: f64, height: f64) -> f64 {
        let mut scale: f64 = 1.0;
        if width > 0.0 && width.is_finite() {
            scale = scale.min(self.max_width / width);
        }
        if height > 0.0 && height.is_finite() {
            scale = scale.min(self.max_height / height);
        }
        scale.clamp(0.01, 1.0)
    }
}

/// Where a comment box for an element at `target` goes, all in window
/// points: below the element, else above it, else over its bottom edge;
/// left-aligned with it; always inside `area` with `margin` around it.
pub fn comment_box_origin(
    target: (f32, f32, f32, f32),
    size: (f32, f32),
    area: (f32, f32, f32, f32),
    margin: f32,
    gap: f32,
) -> (f32, f32) {
    let (tx, ty, _tw, th) = target;
    let (width, height) = size;
    let (ax, ay, aw, ah) = area;
    let (min_x, max_x) = (ax + margin, (ax + aw - margin - width).max(ax + margin));
    let (min_y, max_y) = (ay + margin, (ay + ah - margin - height).max(ay + margin));
    let x = tx.clamp(min_x, max_x);
    let below = ty + th + gap;
    let above = ty - gap - height;
    let y = if below <= max_y {
        below.max(min_y)
    } else if above >= min_y {
        above
    } else {
        max_y
    };
    (x, y)
}

// ---- modes ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DesignMode {
    #[default]
    Browse,
    Comment,
    Edit,
}

impl DesignMode {
    pub const ALL: [DesignMode; 3] = [Self::Browse, Self::Comment, Self::Edit];

    /// The helper's `setMode` argument.
    pub fn as_js(self) -> &'static str {
        match self {
            Self::Browse => "browse",
            Self::Comment => "comment",
            Self::Edit => "edit",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Browse => "Browse",
            Self::Comment => "Comment",
            Self::Edit => "Edit text",
        }
    }
}

// ---- helper messages ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConsoleLevel {
    Log,
    Info,
    Warn,
    Error,
    Debug,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleMessage {
    pub level: ConsoleLevel,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorMessage {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedMessage {
    pub path: String,
    pub title: String,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickMessage {
    pub selector: String,
    pub tag: String,
    pub text: String,
    pub html: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEditMessage {
    pub selector: String,
    pub before: String,
    pub after: String,
    /// The old or new text was too long to send whole and is cut: it's
    /// staged as a comment, never written to the file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// [`PAGE_SETTLE_SCRIPT`] finished: the page is ready for its picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettledMessage {
    /// The whole page, in CSS px.
    pub height: f64,
}

/// The fixed helper → app message set (§3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum BridgeMessage {
    Console(ConsoleMessage),
    Error(ErrorMessage),
    Loaded(LoadedMessage),
    Pick(PickMessage),
    TextEdit(TextEditMessage),
    /// The user pressed a key or the pointer in the page (a trusted event),
    /// which lets a link it activates open in the system browser.
    Gesture,
    /// A page finished settling (inline pages only).
    Settled(SettledMessage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageError {
    TooLarge,
    Invalid(String),
}

/// Validate one raw helper message: size, a known `type`, typed fields and
/// finite numbers. Anything else is dropped by the caller.
pub fn parse_message(raw: &str) -> Result<BridgeMessage, MessageError> {
    if raw.len() > MAX_MESSAGE_BYTES {
        return Err(MessageError::TooLarge);
    }
    let message: BridgeMessage =
        serde_json::from_str(raw).map_err(|error| MessageError::Invalid(error.to_string()))?;
    let finite = |values: &[f64]| values.iter().all(|v| v.is_finite());
    let ok = match &message {
        BridgeMessage::Loaded(loaded) => {
            finite(&[loaded.width, loaded.height]) && valid_relative_path(&loaded.path)
        }
        BridgeMessage::Pick(pick) => {
            finite(&[pick.rect.x, pick.rect.y, pick.rect.width, pick.rect.height])
                && !pick.selector.is_empty()
        }
        BridgeMessage::TextEdit(edit) => !edit.selector.is_empty(),
        BridgeMessage::Settled(settled) => settled.height.is_finite() && settled.height >= 0.0,
        BridgeMessage::Console(_) | BridgeMessage::Error(_) | BridgeMessage::Gesture => true,
    };
    if ok {
        Ok(message)
    } else {
        Err(MessageError::Invalid("out-of-range field".into()))
    }
}

/// `DesignReport` params for a helper message; `textEdit`, `gesture` and
/// `settled` aren't reported.
pub fn report_params(chat_id: &str, message: &BridgeMessage) -> Option<serde_json::Value> {
    let (kind, mut fields) = match message {
        BridgeMessage::Console(console) => ("console", serde_json::to_value(console).ok()?),
        BridgeMessage::Error(error) => ("error", serde_json::to_value(error).ok()?),
        BridgeMessage::Loaded(loaded) => ("loaded", serde_json::to_value(loaded).ok()?),
        BridgeMessage::Pick(pick) => (
            "selection",
            serde_json::json!({ "selection": serde_json::to_value(pick).ok()? }),
        ),
        BridgeMessage::TextEdit(_) | BridgeMessage::Gesture | BridgeMessage::Settled(_) => {
            return None;
        }
    };
    let object = fields.as_object_mut()?;
    object.insert("chatId".into(), chat_id.into());
    object.insert("kind".into(), kind.into());
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn offscreen_sizes_follow_the_viewport() {
        assert_eq!(offscreen_size(Viewport::Desktop, None), (1440.0, 900.0));
        assert_eq!(
            offscreen_size(Viewport::Mobile, Some((600.0, 700.0))),
            (390.0, 844.0)
        );
        assert_eq!(offscreen_size(Viewport::Fit, None), (1280.0, 800.0));
        assert_eq!(
            offscreen_size(Viewport::Fit, Some((612.0, 701.0))),
            (612.0, 701.0)
        );
        // A collapsed pane's size isn't worth rendering at.
        assert_eq!(
            offscreen_size(Viewport::Fit, Some((0.0, 0.0))),
            (1280.0, 800.0)
        );
        assert_eq!(offscreen_size(Viewport::Width(1024), None), (1024.0, 640.0));
        assert_eq!(
            offscreen_size(Viewport::Width(3840), None),
            (3840.0, 1200.0)
        );
    }

    #[test]
    fn snapshot_limits_scale_down_only() {
        let viewport = SnapshotLimits::VIEWPORT;
        assert_eq!(viewport.fit(1200.0, 800.0), 1.0);
        assert!((viewport.fit(2880.0, 1800.0) - 2000.0 / 2880.0).abs() < 1e-9);
        assert!((viewport.fit(780.0, 4000.0) - 0.5).abs() < 1e-9);
        let full = SnapshotLimits::FULL_PAGE;
        assert!((full.fit(2880.0, 6000.0) - 2000.0 / 2880.0).abs() < 1e-9);
        assert!((full.fit(1000.0, 16000.0) - 0.5).abs() < 1e-9);
        assert_eq!(full.fit(0.0, 0.0), 1.0);
    }

    #[test]
    fn comment_boxes_sit_below_above_or_inside() {
        let area = (100.0, 50.0, 600.0, 500.0);
        // Room below: under the element, aligned with its left edge.
        assert_eq!(
            comment_box_origin((200.0, 100.0, 80.0, 20.0), (300.0, 116.0), area, 8.0, 6.0),
            (200.0, 126.0)
        );
        // Near the bottom: above it.
        assert_eq!(
            comment_box_origin((200.0, 480.0, 80.0, 40.0), (300.0, 116.0), area, 8.0, 6.0),
            (200.0, 358.0)
        );
        // A tall element: over its bottom edge, inside the area.
        assert_eq!(
            comment_box_origin((90.0, 40.0, 700.0, 520.0), (300.0, 116.0), area, 8.0, 6.0),
            (108.0, 426.0)
        );
        // Off the right edge: pulled back in.
        assert_eq!(
            comment_box_origin((650.0, 100.0, 40.0, 20.0), (300.0, 116.0), area, 8.0, 6.0),
            (392.0, 126.0)
        );
    }

    #[test]
    fn urls_round_trip_with_percent_encoding() {
        let url = design_url("chat-1", "designs/my page/über#1?.html").unwrap();
        assert_eq!(
            url,
            "halterio-design://chat-1/designs/my%20page/%C3%BCber%231%3F.html"
        );
        assert_eq!(
            parse_design_url(&url, "chat-1").unwrap(),
            "designs/my page/über#1?.html"
        );
        assert_eq!(
            parse_design_url("halterio-design://chat-1/designs/a.html?v=2#top", "chat-1").unwrap(),
            "designs/a.html"
        );
        // WebKit may lowercase the host.
        assert_eq!(
            parse_design_url("halterio-design://abc-def/designs/a.html", "ABC-def").unwrap(),
            "designs/a.html"
        );
    }

    #[test]
    fn urls_reject_bad_input_other_chats_and_schemes() {
        assert_eq!(design_url("", "designs/a.html"), Err(UrlError::BadChat));
        assert_eq!(design_url("a.b", "designs/a.html"), Err(UrlError::BadChat));
        assert_eq!(design_url("chat", "/etc/passwd"), Err(UrlError::BadPath));
        assert_eq!(design_url("chat", "designs/../x"), Err(UrlError::BadPath));
        assert_eq!(design_url("chat", "designs//x"), Err(UrlError::BadPath));
        assert_eq!(design_url("chat", "a\\b"), Err(UrlError::BadPath));
        assert_eq!(
            parse_design_url("halterio-design://other/designs/a.html", "chat"),
            Err(UrlError::OtherChat)
        );
        for url in [
            "https://chat/designs/a.html",
            "file:///designs/a.html",
            "halterio://chat/designs/a.html",
            "halterio-design://user@chat/designs/a.html",
            "halterio-design://chat:80/designs/a.html",
            "not a url",
        ] {
            assert_eq!(
                parse_design_url(url, "chat"),
                Err(UrlError::NotDesign),
                "{url}"
            );
        }
        // Dot segments (even encoded) resolve during URL parsing, as in
        // WebKit, and can't climb above the checkout root.
        for (url, path) in [
            ("halterio-design://chat/designs/%2e%2e/secret", "secret"),
            ("halterio-design://chat/../../etc/passwd", "etc/passwd"),
            ("halterio-design://chat/designs/./a.html", "designs/a.html"),
        ] {
            assert_eq!(parse_design_url(url, "chat").as_deref(), Ok(path), "{url}");
        }
        for url in [
            "halterio-design://chat/",
            "halterio-design://chat/designs/%2F..%2Fx",
            "halterio-design://chat/designs/%FF.html",
            "halterio-design://chat/designs/a%2",
            "halterio-design://chat/designs/a%00.html",
        ] {
            assert_eq!(
                parse_design_url(url, "chat"),
                Err(UrlError::BadPath),
                "{url}"
            );
        }
    }

    #[test]
    fn navigation_stays_in_the_chat_and_sends_links_out() {
        let ours = "halterio-design://chat/designs/b.html";
        assert_eq!(
            navigation_decision(ours, "chat", true, false),
            NavDecision::Allow
        );
        assert_eq!(
            navigation_decision(ours, "chat", false, false),
            NavDecision::Allow
        );
        assert_eq!(
            navigation_decision("https://example.com/x", "chat", true, true),
            NavDecision::OpenExternal("https://example.com/x".into())
        );
        // Script-driven top-level navigation doesn't open the browser.
        assert_eq!(
            navigation_decision("https://example.com/x", "chat", true, false),
            NavDecision::Cancel
        );
        for url in [
            "halterio-design://other/designs/a.html",
            "halterio://settings",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "about:blank",
            "data:text/html,hi",
        ] {
            assert_eq!(
                navigation_decision(url, "chat", true, true),
                NavDecision::Cancel,
                "{url}"
            );
        }
        assert_eq!(
            navigation_decision("https://www.youtube.com/embed/x", "chat", false, false),
            NavDecision::Allow
        );
        assert_eq!(
            navigation_decision("about:srcdoc", "chat", false, false),
            NavDecision::Allow
        );
        assert_eq!(
            navigation_decision("http://example.com", "chat", false, false),
            NavDecision::Cancel
        );
        assert_eq!(
            navigation_decision("halterio-design://other/x.html", "chat", false, false),
            NavDecision::Cancel
        );
    }

    fn page_policy() -> ViewPolicy {
        ViewPolicy::Page {
            world_script: "".into(),
            offscreen: true,
        }
    }

    #[test]
    fn the_page_csp_is_a_sandbox_with_no_way_out() {
        assert!(PAGE_CSP.starts_with("sandbox allow-scripts allow-popups;"));
        assert!(!PAGE_CSP.contains('\n'));
        for forbidden in [
            "allow-same-origin",
            "allow-top-navigation",
            "allow-forms",
            "https:",
            "http:",
            "ws:",
            "'self'",
            "*",
        ] {
            assert!(!PAGE_CSP.contains(forbidden), "{forbidden}");
        }
        for directive in [
            "default-src 'none'",
            "connect-src 'none'",
            "frame-src 'none'",
            "object-src 'none'",
            "base-uri 'none'",
            "form-action 'none'",
        ] {
            assert!(PAGE_CSP.contains(directive), "{directive}");
        }
    }

    #[test]
    fn a_page_gets_its_csp_on_whatever_it_serves() {
        let page = page_policy();
        assert_eq!(page.csp_for("text/html; charset=utf-8"), Some(PAGE_CSP));
        assert_eq!(page.csp_for("image/svg+xml"), Some(PAGE_CSP));
        assert_eq!(page.csp_for("text/css"), Some(PAGE_CSP));
        for mime in ["text/html", "image/svg+xml", "text/css", "image/png"] {
            assert_eq!(ViewPolicy::Design.csp_for(mime), csp_for(mime), "{mime}");
        }
    }

    #[test]
    fn design_navigation_is_navigation_decision() {
        for url in [
            "halterio-design://chat/designs/b.html",
            "halterio-design://other/designs/b.html",
            "https://example.com/x",
            "http://example.com/x",
            "about:blank",
            "about:srcdoc",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "not a url",
        ] {
            for top_level in [false, true] {
                for link in [false, true] {
                    assert_eq!(
                        ViewPolicy::Design.navigation(url, "chat", top_level, link),
                        navigation_decision(url, "chat", top_level, link),
                        "{url} {top_level} {link}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_page_may_only_be_itself() {
        let page = page_policy();
        let own = design_url(PAGE_CHAT, PAGE_PATH).unwrap();
        for url in [
            own.clone(),
            format!("{own}#top"),
            format!("{own}?v=2"),
            own.replace("html-page", "HTML-PAGE"),
        ] {
            assert_eq!(
                page.navigation(&url, PAGE_CHAT, true, false),
                NavDecision::Allow,
                "{url}"
            );
        }
        // Even under a link, nothing else of the scheme is reachable.
        for url in [
            "halterio-design://html-page/designs/other.html",
            "halterio-design://html-page/designs/index.html/x",
            "halterio-design://other/designs/index.html",
        ] {
            for link in [false, true] {
                assert_eq!(
                    page.navigation(url, PAGE_CHAT, true, link),
                    NavDecision::Cancel,
                    "{url}"
                );
            }
        }
    }

    #[test]
    fn only_the_allowed_url_is_the_wanted_document() {
        let own = "halterio-design://html-page/designs/index.html";
        assert!(is_wanted_document(own, own));
        // A Reload after an anchor asks for the page, not the anchor.
        assert!(is_wanted_document(&format!("{own}#there"), own));
        for other in [
            format!("{own}?1"),
            format!("{own}?"),
            format!("{own}/x"),
            "halterio-design://html-page/designs/other.html".to_string(),
        ] {
            assert!(!is_wanted_document(own, &other), "{other}");
        }
    }

    #[test]
    fn a_page_doesnt_look_at_a_huge_url() {
        let page = page_policy();
        let long = format!("https://example.com/{}", "x".repeat(PAGE_MAX_URL));
        assert_eq!(
            page.navigation(&long, PAGE_CHAT, true, true),
            NavDecision::Cancel
        );
        assert!(page.url_fits(PAGE_MAX_URL));
        assert!(!page.url_fits(PAGE_MAX_URL + 1));
        // Design has no such rule.
        assert!(ViewPolicy::Design.url_fits(usize::MAX));
        assert_eq!(
            ViewPolicy::Design.navigation(&long, "chat", true, true),
            navigation_decision(&long, "chat", true, true)
        );
    }

    #[test]
    fn a_page_cancels_every_frame() {
        let page = page_policy();
        let own = design_url(PAGE_CHAT, PAGE_PATH).unwrap();
        for url in [
            own.as_str(),
            "https://www.youtube.com/embed/x",
            "http://127.0.0.1:9/x",
            "about:blank",
            "about:srcdoc",
            "data:text/html,hi",
            "blob:null/1234",
            "halterio-design://html-page/designs/other.html",
        ] {
            for link in [false, true] {
                assert_eq!(
                    page.navigation(url, PAGE_CHAT, false, link),
                    NavDecision::Cancel,
                    "{url} {link}"
                );
            }
        }
    }

    #[test]
    fn a_page_sends_only_links_outside() {
        let page = page_policy();
        // A link, whether it targets the page or no frame at all.
        assert_eq!(
            page.navigation("https://example.com/x?a=1", PAGE_CHAT, true, true),
            NavDecision::OpenExternal("https://example.com/x?a=1".into())
        );
        assert_eq!(
            page.navigation("http://example.com/", PAGE_CHAT, true, true),
            NavDecision::OpenExternal("http://example.com/".into())
        );
        // A script's top-level navigation is cancelled, not opened.
        for url in ["https://example.com/x", "http://127.0.0.1:9/x"] {
            assert_eq!(
                page.navigation(url, PAGE_CHAT, true, false),
                NavDecision::Cancel,
                "{url}"
            );
        }
        // Links to anything but the web go nowhere.
        for url in [
            "halterio://settings",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
            "blob:null/1234",
            "about:blank",
            "mailto:a@example.com",
            "ftp://example.com/x",
            "https://",
            "not a url",
            "",
        ] {
            assert_eq!(
                page.navigation(url, PAGE_CHAT, true, true),
                NavDecision::Cancel,
                "{url}"
            );
        }
    }

    #[test]
    fn only_platforms_that_passed_the_leak_test_run_pages() {
        // A platform joins this list with evidence, not with a flag:
        // `ViewPolicy::pages_supported` says what each one needs.
        #[cfg(not(feature = "html-page-fixture"))]
        assert_eq!(
            ViewPolicy::pages_supported(),
            fixture_passed(macos_major(), crate::design::webkit_version().as_deref())
        );
        #[cfg(feature = "html-page-fixture")]
        assert_eq!(
            ViewPolicy::pages_supported(),
            cfg!(any(target_os = "macos", target_os = "linux", windows))
        );
        #[cfg(not(target_os = "macos"))]
        assert_eq!(macos_major(), None);
        #[cfg(target_os = "macos")]
        assert!(macos_major().is_some_and(|major| major >= 12));
    }

    #[test]
    fn a_new_webkit_is_off_until_the_fixture_passes_on_it() {
        assert_eq!(PAGES_PASSED_WEBKIT, &["21624"]);
        assert_eq!(webkit_train("21624.5.1.11.3"), Some("21624"));
        assert_eq!(webkit_train("21624"), Some("21624"));
        assert_eq!(webkit_train(""), None);
        assert_eq!(webkit_train(".5.1"), None);
        assert_eq!(webkit_train("unknown"), None);
        let (macos, webkit) = (Some(26), Some("21624.5.1.11.3"));
        assert!(fixture_passed(macos, webkit));
        // Both have to have passed, and not knowing is a no.
        assert!(!fixture_passed(macos, Some("21625.1.2")));
        assert!(!fixture_passed(macos, Some("7624.5.1.11")));
        assert!(!fixture_passed(macos, Some("nonsense")));
        assert!(!fixture_passed(macos, None));
        assert!(!fixture_passed(Some(27), webkit));
        assert!(!fixture_passed(None, webkit));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_macs_webkit_version_can_be_read() {
        // Whatever it says, asking mustn't crash, and a train reads from it.
        let version = crate::design::webkit_version().expect("WebKit's bundle");
        assert!(webkit_train(&version).is_some(), "{version}");
    }

    #[test]
    fn a_new_macos_is_off_until_the_fixture_passes_on_it() {
        assert_eq!(PAGES_PASSED_MACOS, &[26]);
        assert_eq!(product_major("26.6.2"), Some(26));
        assert_eq!(product_major("15.0\n"), Some(15));
        assert_eq!(product_major(""), None);
        assert_eq!(product_major("beta"), None);
    }

    #[test]
    fn a_page_is_loaded_when_its_host_asks_and_never_by_itself() {
        let page = page_policy();
        let own = "halterio-design://html-page/designs/index.html";
        let anchor = format!("{own}#a");
        // The host's own load and reload.
        assert!(page.load_allowed(own, None, false, true));
        assert!(page.load_allowed(own, Some(own), true, true));
        // A page reloading itself, however it asks.
        assert!(!page.load_allowed(own, Some(own), true, false));
        assert!(!page.load_allowed(own, Some(own), false, false));
        assert!(!page.load_allowed(&anchor, Some(&anchor), true, false));
        assert!(!page.load_allowed(&format!("{own}?x=1"), Some(own), false, false));
        assert!(!page.load_allowed(own, Some(&anchor), false, false));
        assert!(!page.load_allowed(&format!("{own}?x#a"), Some(own), false, false));
        assert!(!page.load_allowed(own, None, false, false));
        // An anchor loads nothing.
        assert!(page.load_allowed(&anchor, Some(own), false, false));
        assert!(page.load_allowed(&format!("{own}#b"), Some(&anchor), false, false));
        // Design has no such rule.
        assert!(ViewPolicy::Design.load_allowed(own, Some(own), true, false));
    }

    #[test]
    fn the_page_scripts_name_what_they_promise() {
        for name in [
            "RTCPeerConnection",
            "webkitRTCPeerConnection",
            "RTCDataChannel",
            "RTCIceCandidate",
            "RTCSessionDescription",
            "RTCRtpSender",
            "RTCRtpReceiver",
            "RTCRtpTransceiver",
            "speechSynthesis",
            "SpeechSynthesisUtterance",
        ] {
            assert!(PAGE_WORLD_SCRIPT.contains(&format!("\"{name}\"")), "{name}");
        }
        for step in ["document.fonts.ready", "finish()", "pause()", "settled"] {
            assert!(PAGE_SETTLE_SCRIPT.contains(step), "{step}");
        }
    }

    #[test]
    fn settled_messages_are_validated() {
        assert_eq!(
            parse_message(r#"{"type":"settled","height":612}"#),
            Ok(BridgeMessage::Settled(SettledMessage { height: 612.0 }))
        );
        assert!(matches!(
            parse_message(r#"{"type":"settled","height":-1}"#),
            Err(MessageError::Invalid(_))
        ));
        assert_eq!(
            report_params(
                "c",
                &BridgeMessage::Settled(SettledMessage { height: 1.0 })
            ),
            None
        );
    }

    #[test]
    fn viewport_zoom_scales_down_but_never_up() {
        let fit = viewport_layout(600.0, Viewport::Fit);
        assert_eq!((fit.width, fit.zoom), (600.0, 1.0));
        let desktop = viewport_layout(720.0, Viewport::Desktop);
        assert_eq!(desktop.width, 720.0);
        assert!((desktop.zoom - 0.5).abs() < 1e-9);
        assert!((f64::from(desktop.width) / desktop.zoom - 1440.0).abs() < 1e-6);
        let mobile = viewport_layout(600.0, Viewport::Mobile);
        assert_eq!((mobile.width, mobile.zoom), (390.0, 1.0));
        let tablet = viewport_layout(417.0, Viewport::Tablet);
        assert!((tablet.zoom - 0.5).abs() < 1e-9);
        let collapsed = viewport_layout(0.0, Viewport::Desktop);
        assert_eq!(collapsed.width, 0.0);
        assert!(collapsed.zoom > 0.0);
        assert_eq!(viewport_layout(f32::NAN, Viewport::Fit).width, 0.0);
    }

    #[test]
    fn viewport_wire_form_matches_the_engine() {
        assert_eq!(
            Viewport::from_wire(&json!("Tablet")),
            Some(Viewport::Tablet)
        );
        assert_eq!(Viewport::from_wire(&json!(1440)), Some(Viewport::Desktop));
        assert_eq!(
            Viewport::from_wire(&json!("1024px")),
            Some(Viewport::Width(1024))
        );
        assert_eq!(Viewport::from_wire(&json!(100)), None);
        assert_eq!(Viewport::from_wire(&json!("huge")), None);
        assert_eq!(Viewport::from_wire(&json!(true)), None);
        for viewport in [Viewport::Fit, Viewport::Mobile, Viewport::Width(1000)] {
            assert_eq!(Viewport::from_wire(&viewport.to_wire()), Some(viewport));
        }
        assert_eq!(Viewport::Desktop.label(), "1440");
    }

    #[test]
    fn design_files_are_html_under_designs() {
        let designs = filter_designs([
            "designs/landing.html",
            "designs/marketing/Pricing.HTML",
            "designs/old.htm",
            "designs/shared.css",
            "designs/.drafts/x.html",
            "src/index.html",
            "designs.html",
            "designs/landing.html",
            "designs/../x.html",
        ]);
        assert_eq!(
            designs,
            vec![
                "designs/landing.html",
                "designs/marketing/Pricing.HTML",
                "designs/old.htm"
            ]
        );
        assert_eq!(
            design_label("designs/marketing/landing.html"),
            "marketing/landing"
        );
        assert!(change_reloads("designs/shared.css", Some("designs/a.html")));
        assert!(change_reloads("designs/a.html", Some("designs/a.html")));
        assert!(!change_reloads("src/main.rs", Some("designs/a.html")));
        assert!(change_relists("designs/new.html"));
        assert!(change_relists("designs/sub"));
        assert!(!change_relists("designs/shared.css"));
        // Exports written by the surface don't reload or relist.
        assert!(!change_reloads(
            "designs/exports/a.png",
            Some("designs/a.html")
        ));
        assert!(!change_reloads("designs/exports", Some("designs/a.html")));
        assert!(!change_reloads(
            "designs/canvas.json",
            Some("designs/a.html")
        ));
        assert!(!change_relists("designs/canvas.json"));
        assert!(!change_relists("designs/exports"));
        // Temp files and other hidden paths change nothing.
        for hidden in [
            "designs/.halterio-save-0b6f.tmp",
            "designs/.canvas.json.123.tmp",
            "designs/.DS_Store",
            "designs/.drafts",
            "designs/.drafts/a.html",
        ] {
            assert!(!change_reloads(hidden, Some("designs/a.html")), "{hidden}");
            assert!(!change_relists(hidden), "{hidden}");
        }
    }

    #[test]
    fn only_files_under_designs_are_servable() {
        assert!(is_servable_path("designs/a.html"));
        assert!(is_servable_path("designs/assets/logo.svg"));
        for path in [
            ".env",
            ".git/config",
            "src/main.rs",
            "designs",
            "designs/.secret.json",
            "designs/.drafts/a.html",
            "designs/../.env",
            "designsx/a.html",
        ] {
            assert!(!is_servable_path(path), "{path}");
        }
    }

    #[test]
    fn committed_urls_are_designs_other_files_or_foreign() {
        assert_eq!(
            committed_page("halterio-design://chat/designs/b.html#top", "chat"),
            CommittedPage::Design("designs/b.html".into())
        );
        assert_eq!(
            committed_page("halterio-design://chat/designs/assets/logo.svg", "chat"),
            CommittedPage::OffDesign("designs/assets/logo.svg".into())
        );
        assert_eq!(
            committed_page("halterio-design://chat/designs/notes.txt", "chat"),
            CommittedPage::OffDesign("designs/notes.txt".into())
        );
        for url in [
            "halterio-design://other/designs/b.html",
            "about:blank",
            "https://example.com/designs/b.html",
        ] {
            assert_eq!(committed_page(url, "chat"), CommittedPage::Foreign, "{url}");
        }
    }

    #[test]
    fn documents_get_a_csp_that_keeps_connections_home() {
        assert_eq!(csp_for("text/html; charset=utf-8"), Some(DOCUMENT_CSP));
        assert_eq!(csp_for("text/html"), Some(DOCUMENT_CSP));
        assert_eq!(csp_for("image/svg+xml"), Some(DOCUMENT_CSP));
        assert_eq!(csp_for("text/css"), None);
        assert_eq!(csp_for("image/png"), None);
        assert!(DOCUMENT_CSP.contains("connect-src 'self';"));
        assert!(DOCUMENT_CSP.contains("script-src 'self' https: data: blob: 'unsafe-inline'"));
        assert!(DOCUMENT_CSP.contains("font-src 'self' https:"));
        assert!(!DOCUMENT_CSP.contains('\n'));
    }

    #[test]
    fn links_open_outside_only_right_after_a_gesture_on_screen() {
        let now = std::time::Duration::ZERO;
        let recent = Some(std::time::Duration::from_millis(200));
        let stale = Some(std::time::Duration::from_millis(1500));
        assert!(may_open_external(true, recent, None));
        assert!(may_open_external(true, recent, stale));
        // No gesture, an old one, a hidden view, or one too soon after the last.
        assert!(!may_open_external(true, None, None));
        assert!(!may_open_external(true, stale, None));
        assert!(!may_open_external(false, recent, None));
        assert!(!may_open_external(true, recent, Some(now)));
    }

    #[test]
    fn the_report_queue_drops_console_entries_first() {
        let entry = |kind: &str, n: usize| ((), json!({ "kind": kind, "n": n }));
        let mut queue = std::collections::VecDeque::new();
        queue_report(&mut queue, entry("loaded", 0), 3);
        queue_report(&mut queue, entry("console", 1), 3);
        queue_report(&mut queue, entry("error", 2), 3);
        // Full: the oldest console entry goes.
        queue_report(&mut queue, entry("console", 3), 3);
        let ns = |queue: &std::collections::VecDeque<((), serde_json::Value)>| {
            queue
                .iter()
                .map(|(_, params)| params["n"].as_u64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ns(&queue), vec![0, 2, 3]);
        // Selections and loads are kept even when that means dropping
        // console entries...
        queue_report(&mut queue, entry("selection", 4), 3);
        queue_report(&mut queue, entry("loaded", 5), 3);
        assert_eq!(ns(&queue), vec![0, 4, 5]);
        // ...and a console entry with nothing to make room for is dropped.
        queue_report(&mut queue, entry("console", 6), 3);
        assert_eq!(ns(&queue), vec![0, 4, 5]);
        queue_report(&mut queue, entry("selection", 7), 3);
        assert_eq!(ns(&queue), vec![0, 4, 5, 7]);
    }

    #[test]
    fn messages_are_typed_and_size_limited() {
        let console = parse_message(r#"{"type":"console","level":"warn","message":"hi"}"#);
        assert!(matches!(
            console,
            Ok(BridgeMessage::Console(ConsoleMessage {
                level: ConsoleLevel::Warn,
                ..
            }))
        ));
        let pick = parse_message(
            r#"{"type":"pick","selector":"main > h1","tag":"h1","text":"Hi","html":"<h1>Hi</h1>","rect":{"x":1,"y":2,"width":3,"height":4}}"#,
        );
        assert!(matches!(pick, Ok(BridgeMessage::Pick(_))));
        assert!(matches!(
            parse_message(r#"{"type":"textEdit","selector":"p","before":"a","after":"b"}"#),
            Ok(BridgeMessage::TextEdit(TextEditMessage {
                truncated: false,
                ..
            }))
        ));
        assert!(matches!(
            parse_message(
                r#"{"type":"textEdit","selector":"p","before":"a","after":"b…","truncated":true}"#
            ),
            Ok(BridgeMessage::TextEdit(TextEditMessage {
                truncated: true,
                ..
            }))
        ));
        assert_eq!(
            parse_message(r#"{"type":"gesture"}"#),
            Ok(BridgeMessage::Gesture)
        );
        assert!(matches!(
            parse_message(
                r#"{"type":"loaded","path":"designs/a.html","title":"A","width":800,"height":2000}"#
            ),
            Ok(BridgeMessage::Loaded(_))
        ));
        for raw in [
            r#"{"type":"eval","code":"x"}"#,
            r#"{"type":"console","level":"shout","message":"x"}"#,
            r#"{"type":"console"}"#,
            r#"{"type":"pick","selector":"","tag":"a","text":"","html":"","rect":{"x":0,"y":0,"width":0,"height":0}}"#,
            r#"{"type":"loaded","path":"/etc/passwd","title":"","width":1,"height":1}"#,
            r#"["console"]"#,
            "not json",
        ] {
            assert!(
                matches!(parse_message(raw), Err(MessageError::Invalid(_))),
                "{raw}"
            );
        }
        let big = format!(
            r#"{{"type":"console","level":"log","message":"{}"}}"#,
            "x".repeat(MAX_MESSAGE_BYTES)
        );
        assert_eq!(parse_message(&big), Err(MessageError::TooLarge));
    }

    #[test]
    fn reports_carry_the_chat_and_kind() {
        let console =
            parse_message(r#"{"type":"console","level":"error","message":"boom","line":3}"#)
                .unwrap();
        assert_eq!(
            report_params("c", &console).unwrap(),
            json!({"chatId":"c","kind":"console","level":"error","message":"boom","line":3})
        );
        let loaded = parse_message(
            r#"{"type":"loaded","path":"designs/a.html","title":"A","width":800,"height":1200}"#,
        )
        .unwrap();
        assert_eq!(
            report_params("c", &loaded).unwrap(),
            json!({"chatId":"c","kind":"loaded","path":"designs/a.html","title":"A","width":800.0,"height":1200.0})
        );
        let pick = parse_message(r##"{"type":"pick","selector":"#a","tag":"a","text":"Go","html":"<a id=a>Go</a>","rect":{"x":1,"y":2,"width":3,"height":4}}"##).unwrap();
        assert_eq!(
            report_params("c", &pick).unwrap(),
            json!({"chatId":"c","kind":"selection","selection":{"selector":"#a","tag":"a","text":"Go","html":"<a id=a>Go</a>","rect":{"x":1.0,"y":2.0,"width":3.0,"height":4.0}}})
        );
        let edit = parse_message(r#"{"type":"textEdit","selector":"p","before":"a","after":"b"}"#)
            .unwrap();
        assert_eq!(report_params("c", &edit), None);
        assert_eq!(report_params("c", &BridgeMessage::Gesture), None);
    }

    #[test]
    fn pdf_pages_are_counted_without_the_page_tree() {
        let pdf = b"%PDF-1.4\n1 0 obj << /Type /Pages /Kids [2 0 R 3 0 R] >>\n\
            2 0 obj << /Type /Page /MediaBox [0 0 10 10] >>\n\
            3 0 obj <</Type/Page/Parent 1 0 R>>\n4 0 obj << /Type /PageLabel >>";
        assert_eq!(pdf_page_count(pdf), 2);
        assert_eq!(pdf_page_count(b"not a pdf"), 0);
        assert_eq!(taller_pdf_page(1000.0, 0), Some(1164.0));
        assert_eq!(taller_pdf_page(1000.0, 3), None);
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([200, 100, 50]));
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn snapshots_scale_down_only() {
        let shot = png(400, 1000);
        let half = scale_png(shot.clone(), 200, 500).unwrap();
        assert_eq!(png_dimensions(&half), Some((200, 500)));
        // Already there (or off by a pixel), or asked to grow: untouched.
        assert_eq!(scale_png(shot.clone(), 401, 1000).unwrap(), shot);
        assert_eq!(scale_png(shot.clone(), 800, 2000).unwrap(), shot);
        assert!(scale_png(b"GIF89a".to_vec(), 1, 1).is_err());
    }

    #[test]
    fn image_pdfs_are_one_page_of_the_image() {
        let pdf = image_pdf(&png(40, 100), 30.0, 75.0).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        assert_eq!(pdf_page_count(&pdf), 1);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 30.00 75.00]"));
        assert!(text.contains("/Width 40 /Height 100"));
        // The xref points at each object.
        let xref = text.rfind("startxref\n").unwrap();
        let start: usize = text[xref + 10..].lines().next().unwrap().parse().unwrap();
        assert!(pdf[start..].starts_with(b"xref\n0 6\n"));
        let table = String::from_utf8_lossy(&pdf[start..]).to_string();
        for (n, line) in table.lines().skip(3).take(5).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj", n + 1).as_bytes()));
        }
    }

    #[test]
    fn png_sizes_come_from_the_header() {
        let mut png = vec![
            0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13,
        ];
        png.extend(b"IHDR");
        png.extend(1280u32.to_be_bytes());
        png.extend(720u32.to_be_bytes());
        assert_eq!(png_dimensions(&png), Some((1280, 720)));
        assert_eq!(png_dimensions(b"GIF89a"), None);
    }
}
