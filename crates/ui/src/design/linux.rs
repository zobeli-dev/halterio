//! Linux boundary for the Design view: WebKitGTK in a helper process of its
//! own (`linux/helper.c`, never the browser's), one page per design view,
//! each with an ephemeral web context, the `halterio-design` scheme answered
//! by the app, its helper script in a private script world, and navigation
//! held to the chat's designs (docs/design/design-canvas.md §3).
//!
//! Pages render offscreen; GPUI paints their frames and owns the pointer
//! and keyboard, forwarding what reaches the page, as the Linux browser does
//! (`browser/linux`). A reader thread turns the helper's packets into
//! [`NativeEvent`]s; replies (evaluations, snapshots, PDFs) are matched to
//! their callers on the GPUI thread.

use super::model::{self, ViewPolicy};
use crate::browser::model::Presentation;
use gpui::{Bounds, CursorStyle, MouseButton, Pixels, RenderImage, Window};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    process::{Child, ChildStdin, Command, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

const BRIDGE_JS: &str = include_str!("bridge.js");
const RELAY_JS: &str = include_str!("relay.js");
/// Full-page PDFs stop here (CSS px), like a very long page.
const MAX_CAPTURE_HEIGHT: f64 = 16_384.0;
/// What a PDF needs to know about the page, read in the helper's world.
const METRICS_JS: &str = "JSON.stringify({ width: document.documentElement ? \
     document.documentElement.clientWidth : window.innerWidth, \
     docHeight: Math.max(document.documentElement ? document.documentElement.scrollHeight : 0, \
       document.body ? document.body.scrollHeight : 0) })";

pub(super) type Sender = tokio::sync::mpsc::UnboundedSender<NativeEvent>;

/// A snapshot as it crosses to the view: already a PNG, from the helper.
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
    /// A new frame to paint.
    Frame,
    /// An answer to one of the view's requests, or a pointer cursor.
    Reply(Reply),
    /// Text the user copied in the page.
    Clipboard(String),
}

pub(super) enum Reply {
    Eval {
        token: u32,
        result: Result<Option<String>, String>,
    },
    Snapshot {
        token: u32,
        result: Result<Vec<u8>, String>,
    },
    Pdf {
        token: u32,
        result: Result<Vec<u8>, String>,
    },
    Cursor(CursorStyle),
}

// ---- helper process ---------------------------------------------------------------

struct Worker {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    routes: Arc<Mutex<HashMap<u32, Weak<Route>>>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // EOF asks the helper to quit; a hung one is killed.
        if let Ok(stdin) = self.stdin.get_mut() {
            stdin.take();
        }
        if let Ok(child) = self.child.get_mut() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Worker {
    fn send(&self, id: u32, mut command: Value) -> Result<(), String> {
        command["id"] = id.into();
        let data = serde_json::to_vec(&command).map_err(|error| error.to_string())?;
        let mut stdin = self.stdin.lock().unwrap();
        let pipe = stdin.as_mut().ok_or("The design helper is shutting down")?;
        pipe.write_all(&(data.len() as u32).to_le_bytes())
            .and_then(|_| pipe.write_all(&data))
            .map_err(|error| error.to_string())
    }

    fn alive(&self) -> bool {
        self.child
            .lock()
            .unwrap()
            .try_wait()
            .is_ok_and(|status| status.is_none())
    }
}

fn helper_path() -> Result<std::path::PathBuf, String> {
    use sha2::{Digest, Sha256};
    const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/halterio-webkit-design"));
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".cache"))
        })
        .ok_or("Couldn’t find the cache folder")?
        .join("halterio/design");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let path = root.join(format!("webkit-design-{:x}", Sha256::digest(HELPER)));
    if std::fs::read(&path).ok().as_deref() != Some(HELPER) {
        let temp = root.join(format!(
            ".webkit-design-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let result = (|| -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&temp)?;
            file.write_all(HELPER)?;
            file.sync_all()?;
            std::fs::rename(&temp, &path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(|error| error.to_string())?;
    }
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    Ok(path)
}

fn read_packet(stdout: &mut impl Read) -> std::io::Result<(u8, u32, Vec<u8>)> {
    let mut header = [0u8; 9];
    stdout.read_exact(&mut header)?;
    let id = u32::from_le_bytes(header[1..5].try_into().unwrap());
    let length = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
    if length > 8192 * 8192 * 4 + 12 {
        return Err(std::io::Error::other("design packet is too large"));
    }
    let mut data = vec![0; length];
    stdout.read_exact(&mut data)?;
    Ok((header[0], id, data))
}

/// The design helper, started on first use and again after it exited.
/// Blocking: called only on a page's startup thread.
fn worker() -> Result<Arc<Worker>, String> {
    static WORKER: OnceLock<Mutex<Option<Arc<Worker>>>> = OnceLock::new();
    let mut current = WORKER.get_or_init(Default::default).lock().unwrap();
    if let Some(worker) = current.as_ref().filter(|worker| worker.alive()) {
        return Ok(worker.clone());
    }
    let mut child = Command::new(helper_path()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| {
            crate::user_error::logged("Couldn’t start WebKitGTK. Install the WebKitGTK 4.1 runtime.", &error)
        })?;
    let stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = match read_packet(&mut stdout) {
            Ok((b'R', 0, _)) => Ok(stdout),
            Ok((b'E', 0, message)) => Err(String::from_utf8_lossy(&message).into_owned()),
            Ok(_) => Err("The design helper answered unexpectedly.".into()),
            Err(error) => Err(crate::user_error::logged(
                "Couldn’t start the design helper. Check the WebKitGTK 4.1 runtime and the display.",
                &error,
            )),
        };
        let _ = ready_tx.send(result);
    });
    let stdout = match ready_rx.recv_timeout(std::time::Duration::from_secs(10)) {
        Ok(Ok(stdout)) => stdout,
        result => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(match result {
                Ok(Err(error)) => error,
                _ => "The design helper didn’t start in time.".into(),
            });
        }
    };
    let routes: Arc<Mutex<HashMap<u32, Weak<Route>>>> = Arc::default();
    let reader = routes.clone();
    std::thread::Builder::new()
        .name("design-frames".into())
        .spawn(move || read_packets(stdout, reader))
        .map_err(|error| error.to_string())?;
    let worker = Arc::new(Worker {
        child: Mutex::new(child),
        stdin: Mutex::new(Some(stdin)),
        routes,
    });
    *current = Some(worker.clone());
    Ok(worker)
}

fn read_packets(mut stdout: impl Read, routes: Arc<Mutex<HashMap<u32, Weak<Route>>>>) {
    while let Ok((kind, id, data)) = read_packet(&mut stdout) {
        let route = routes.lock().unwrap().get(&id).and_then(Weak::upgrade);
        if let Some(route) = route {
            route.packet(kind, data);
        }
    }
    // The helper exited: every page says so; Reload starts it again.
    for route in routes.lock().unwrap().values().filter_map(Weak::upgrade) {
        let _ = route.tx.send(NativeEvent::Failed(
            "The design helper stopped. Reload to continue.".into(),
        ));
    }
}

// ---- a page's link to the helper ------------------------------------------------------

enum Link {
    /// Commands sent before the helper was ready, in order.
    Starting(Vec<Value>),
    Ready(Arc<Worker>),
    Failed,
}

/// What a snapshot is scaled to once its PNG arrives.
#[derive(Clone, Copy)]
struct Capture {
    zoom: f64,
    limits: model::SnapshotLimits,
}

struct Route {
    id: u32,
    chat: String,
    policy: ViewPolicy,
    /// A page: its host asked for a load, which is one document, or a page
    /// could make the app copy it again and again.
    document_wanted: AtomicBool,
    tx: Sender,
    link: Mutex<Link>,
    frame: Mutex<Option<(Arc<RenderImage>, f32)>>,
    frame_pending: AtomicBool,
    captures: Mutex<HashMap<u32, Capture>>,
}

impl Route {
    fn send(&self, command: Value) {
        match &mut *self.link.lock().unwrap() {
            Link::Starting(queue) => queue.push(command),
            Link::Ready(worker) => {
                let _ = worker.send(self.id, command);
            }
            Link::Failed => {}
        }
    }

    /// The next navigation is the host's own.
    fn expect_load(&self) {
        self.document_wanted.store(true, Ordering::Release);
    }

    /// Whether a request for a page's document is the one its host asked for.
    fn document_allowed(&self) -> bool {
        matches!(self.policy, ViewPolicy::Design)
            || self.document_wanted.swap(false, Ordering::AcqRel)
    }

    /// One packet from the helper (reader thread).
    fn packet(&self, kind: u8, data: Vec<u8>) {
        let text = || String::from_utf8_lossy(&data).into_owned();
        let event = match kind {
            b'F' => {
                let Some(frame) = frame_of(data) else { return };
                *self.frame.lock().unwrap() = Some(frame);
                // At most one frame waits for the UI.
                if self.frame_pending.swap(true, Ordering::AcqRel) {
                    return;
                }
                NativeEvent::Frame
            }
            b'A' => {
                let Ok(request) = serde_json::from_slice::<Value>(&data) else {
                    return;
                };
                let (Some(req), Some(uri)) = (request["req"].as_u64(), request["uri"].as_str())
                else {
                    return;
                };
                // Only the chat's files under designs/ (the engine refuses
                // the rest too).
                match model::parse_design_url(uri, &self.chat)
                    .ok()
                    .filter(|path| model::is_servable_path(path))
                    .filter(|_| self.document_allowed())
                {
                    Some(path) => NativeEvent::Asset { task: req, path },
                    None => {
                        self.send(not_found(req));
                        return;
                    }
                }
            }
            b'M' if data.len() <= model::MAX_MESSAGE_BYTES => NativeEvent::Message(text()),
            b'X' => NativeEvent::OpenExternal(text()),
            b'C' => NativeEvent::Committed(text()),
            b'L' if data == b"started" => NativeEvent::Started,
            b'L' if data == b"finished" => NativeEvent::Finished,
            b'E' => NativeEvent::Failed(text()),
            b'T' => NativeEvent::Crashed,
            b'K' => NativeEvent::Clipboard(text()),
            b'U' => NativeEvent::Reply(Reply::Cursor(match data.as_slice() {
                b"pointer" => CursorStyle::PointingHand,
                b"text" => CursorStyle::IBeam,
                _ => CursorStyle::Arrow,
            })),
            b'J' => {
                let Ok(reply) = serde_json::from_slice::<Value>(&data) else {
                    return;
                };
                let Some(token) = reply["token"].as_u64() else {
                    return;
                };
                let result = match reply["error"].as_str() {
                    Some(error) => Err(error.to_string()),
                    None => Ok(reply["value"].as_str().map(str::to_owned)),
                };
                NativeEvent::Reply(Reply::Eval {
                    token: token as u32,
                    result,
                })
            }
            b'P' => {
                let Some((token, result)) = token_reply(&data) else {
                    return;
                };
                // Scaled here, off the UI thread.
                let capture = self.captures.lock().unwrap().remove(&token);
                let result = result.and_then(|png| match capture {
                    Some(capture) => fit_snapshot(png, capture),
                    None => Ok(png),
                });
                NativeEvent::Reply(Reply::Snapshot { token, result })
            }
            b'D' => {
                let Some((token, result)) = token_reply(&data) else {
                    return;
                };
                NativeEvent::Reply(Reply::Pdf { token, result })
            }
            _ => return,
        };
        let _ = self.tx.send(event);
    }
}

fn not_found(req: u64) -> Value {
    json!({ "cmd": "asset", "req": req, "status": 404, "mime": "text/plain; charset=utf-8",
            "data": "Tm90IGZvdW5k" })
}

fn frame_of(mut data: Vec<u8>) -> Option<(Arc<RenderImage>, f32)> {
    if data.len() < 12 {
        return None;
    }
    let width = u32::from_le_bytes(data[..4].try_into().ok()?);
    let height = u32::from_le_bytes(data[4..8].try_into().ok()?);
    let scale = f32::from_bits(u32::from_le_bytes(data[8..12].try_into().ok()?));
    if !scale.is_finite() || !(0.5..=4.).contains(&scale) {
        return None;
    }
    data.drain(..12);
    let pixels = image::RgbaImage::from_raw(width, height, data)?;
    Some((
        Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        scale,
    ))
}

/// A `P`/`D` packet: the token, a status byte, the bytes or an error.
fn token_reply(data: &[u8]) -> Option<(u32, Result<Vec<u8>, String>)> {
    let token = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let body = data.get(5..)?.to_vec();
    Some((
        token,
        match data.get(4)? {
            0 => Ok(body),
            _ => Err(String::from_utf8_lossy(&body).into_owned()),
        },
    ))
}

/// A snapshot comes in the view's device pixels (CSS px × zoom × scale);
/// it goes out at the page's own scale (CSS px × scale), within `limits`.
fn fit_snapshot(png: Vec<u8>, capture: Capture) -> Result<Vec<u8>, String> {
    let (width, height) = model::png_dimensions(&png).ok_or("The snapshot isn't a PNG.")?;
    let zoom = if capture.zoom > 0.0 {
        capture.zoom
    } else {
        1.0
    };
    let (width, height) = (f64::from(width) / zoom, f64::from(height) / zoom);
    let fit = capture.limits.fit(width, height);
    model::scale_png(
        png,
        (width * fit).round().max(1.0) as u32,
        (height * fit).round().max(1.0) as u32,
    )
}

// ---- the view ------------------------------------------------------------------

type Completion = Box<dyn FnOnce(Result<Option<String>, String>)>;
type SnapshotDone = Box<dyn FnOnce(Result<Vec<u8>, String>)>;

struct PdfJob {
    width: f64,
    height: f64,
    attempt: u32,
    done: SnapshotDone,
}

pub(super) struct Host {
    route: Arc<Route>,
    presentation: Cell<Presentation>,
    shown: Cell<bool>,
    failed: Cell<bool>,
    staged: Cell<bool>,
    capturing: Cell<u32>,
    /// What was last sent: rendering and frame streaming; size.
    visibility: Cell<Option<(bool, bool)>>,
    size: Cell<Option<(u32, u32, f32, f64)>>,
    scale: Cell<f32>,
    zoom: Cell<f64>,
    /// Where the page was last drawn (window points).
    web: Cell<Option<Bounds<Pixels>>>,
    image: RefCell<Option<(Arc<RenderImage>, f32)>>,
    cursor: Cell<CursorStyle>,
    pressed: Cell<Option<MouseButton>>,
    next_token: Cell<u32>,
    evaluations: RefCell<HashMap<u32, Completion>>,
    snapshots: RefCell<HashMap<u32, SnapshotDone>>,
    pdfs: RefCell<HashMap<u32, PdfJob>>,
    pending_scroll: Cell<Option<(f64, f64)>>,
    reload_waiting: Cell<Option<u64>>,
    reload_count: Cell<u64>,
}

pub(super) struct NativeDesign(Rc<Host>);

/// The `create` command: an inline page adds its `policy`, which the helper
/// holds to strict navigation and refuses if a switch it needs is missing.
fn create_command(chat: &str, policy: &ViewPolicy) -> Result<Value, String> {
    let mut create = json!({ "cmd": "create", "chat": chat,
                             "bridge": BRIDGE_JS, "relay": RELAY_JS });
    if let ViewPolicy::Page { world_script, .. } = policy {
        let page = model::design_url(chat, model::PAGE_PATH).map_err(|error| error.to_string())?;
        create["policy"] = json!({
            "page": page,
            "worldScript": &**world_script,
            "pageScript": model::PAGE_WORLD_SCRIPT,
        });
    }
    Ok(create)
}

impl NativeDesign {
    pub fn new(
        window: &Window,
        chat_id: &str,
        policy: &ViewPolicy,
        tx: Sender,
    ) -> Result<Self, String> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        if !model::valid_chat_id(chat_id) {
            return Err("This chat can’t show designs".into());
        }
        let create = create_command(chat_id, policy)?;
        let route = Arc::new(Route {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            chat: chat_id.to_string(),
            policy: policy.clone(),
            document_wanted: AtomicBool::new(false),
            tx,
            link: Mutex::new(Link::Starting(Vec::new())),
            frame: Mutex::new(None),
            frame_pending: AtomicBool::new(false),
            captures: Mutex::new(HashMap::new()),
        });
        // Extract, spawn and handshake off the UI thread.
        let starting = route.clone();
        std::thread::Builder::new()
            .name("design-startup".into())
            .spawn(move || {
                let route = starting;
                let mut link = route.link.lock().unwrap();
                match worker() {
                    Ok(worker) => {
                        worker
                            .routes
                            .lock()
                            .unwrap()
                            .insert(route.id, Arc::downgrade(&route));
                        let queued =
                            match std::mem::replace(&mut *link, Link::Ready(worker.clone())) {
                                Link::Starting(queue) => queue,
                                _ => Vec::new(),
                            };
                        for command in std::iter::once(create).chain(queued) {
                            let _ = worker.send(route.id, command);
                        }
                    }
                    Err(error) => {
                        *link = Link::Failed;
                        let _ = route.tx.send(NativeEvent::Failed(format!(
                            "The design view couldn’t start: {error}"
                        )));
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self(Rc::new(Host {
            route,
            presentation: Cell::new(Presentation::Hidden),
            shown: Cell::new(false),
            failed: Cell::new(false),
            staged: Cell::new(false),
            capturing: Cell::new(0),
            visibility: Cell::new(None),
            size: Cell::new(None),
            scale: Cell::new(window.scale_factor()),
            zoom: Cell::new(1.0),
            web: Cell::new(None),
            image: RefCell::new(None),
            cursor: Cell::new(CursorStyle::Arrow),
            pressed: Cell::new(None),
            next_token: Cell::new(1),
            evaluations: RefCell::new(HashMap::new()),
            snapshots: RefCell::new(HashMap::new()),
            pdfs: RefCell::new(HashMap::new()),
            pending_scroll: Cell::new(None),
            reload_waiting: Cell::new(None),
            reload_count: Cell::new(0),
        })))
    }

    pub fn load(&self, url: &str) -> Result<(), String> {
        let host = &self.0;
        host.pending_scroll.set(None);
        host.reload_waiting.set(None);
        host.failed.set(false);
        host.update_visibility();
        host.route.expect_load();
        host.route.send(json!({ "cmd": "load", "url": url }));
        Ok(())
    }

    /// Reload, coming back to the same scroll position. Returns the
    /// reload's number while it waits for the page to say where it's
    /// scrolled: pass it to [`Self::reload_now`] after a moment.
    pub fn reload(&self) -> Option<u64> {
        let host = &self.0;
        host.failed.set(false);
        host.update_visibility();
        if !host.shown.get() {
            host.reload_waiting.set(None);
            host.route.expect_load();
            host.route.send(json!({ "cmd": "reload" }));
            return None;
        }
        let token = host.reload_count.get() + 1;
        host.reload_count.set(token);
        host.reload_waiting.set(Some(token));
        let weak = Rc::downgrade(host);
        host.evaluate(
            "__halterioDesign.metrics()",
            Some(Box::new(move |result| {
                let Some(host) = weak.upgrade() else { return };
                if host.reload_waiting.get() != Some(token) {
                    return; // reloaded without it already
                }
                host.reload_waiting.set(None);
                if let Some(scroll) = result.ok().flatten().and_then(|json| scroll_of(&json)) {
                    host.pending_scroll.set(Some(scroll));
                }
                host.route.expect_load();
                host.route.send(json!({ "cmd": "reload" }));
            })),
        );
        Some(token)
    }

    pub fn reload_now(&self, token: u64) {
        let host = &self.0;
        if host.reload_waiting.get() == Some(token) {
            host.reload_waiting.set(None);
            host.route.expect_load();
            host.route.send(json!({ "cmd": "reload" }));
        }
    }

    /// Requests the page stopped meanwhile are answered harmlessly.
    pub fn wants_asset(&self, _id: u64) -> bool {
        true
    }

    pub fn respond(&self, task: u64, result: Result<(String, Vec<u8>), String>) {
        use base64::Engine as _;
        match result {
            Ok((mime, bytes)) => self.0.route.send(json!({
                "cmd": "asset", "req": task, "status": 200, "mime": mime,
                "csp": self.0.route.policy.csp_for(&mime).unwrap_or(""),
                "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            })),
            Err(_) => self.0.route.send(not_found(task)),
        }
    }

    /// WebKitGTK's `prefers-color-scheme` follows the helper's GTK theme,
    /// which every page shares, so a page gets its appearance from the
    /// theme's `color-scheme` alone.
    pub fn set_dark(&self, _dark: bool) {}

    /// The app window's scale, for a page that's never placed in it.
    pub fn set_render_scale(&self, scale: f32) {
        self.0.scale.set(scale);
    }

    /// Run `script` in the helper's world; nothing comes back.
    pub fn run_in_world(&self, script: &str) {
        self.0.evaluate(script, None);
    }

    /// End the web process now, hung or not. An ephemeral context has a
    /// process of its own, so this can't reach another page.
    pub fn kill(&self) {
        self.0.route.send(json!({ "cmd": "kill" }));
    }

    pub fn present(&self, presentation: Presentation) {
        let host = &self.0;
        host.presentation.set(presentation);
        if presentation != Presentation::Hidden {
            host.staged.set(false);
        } else {
            host.pressed.set(None);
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

    pub fn highlight(&self, selector: Option<&str>) {
        let argument = selector
            .and_then(|selector| serde_json::to_string(selector).ok())
            .unwrap_or_else(|| "null".into());
        self.0
            .evaluate(&format!("__halterioDesign.highlight({argument})"), None);
    }

    /// GPUI routes the keyboard; whatever takes focus (a comment box) has it.
    pub fn release_focus(&self) {}

    /// Lay the page out at `width`×`height` CSS px, unzoomed, while the
    /// view isn't on screen, so it can be rendered for an agent. The next
    /// on-screen sync puts it back.
    pub fn stage_offscreen(&self, width: f64, height: f64) {
        let host = &self.0;
        if host.presentation.get() != Presentation::Hidden {
            return;
        }
        host.staged.set(true);
        host.zoom.set(1.0);
        let scale = host.scale.get().max(0.5);
        host.resize(
            (width.max(1.0) * f64::from(scale)).round() as u32,
            (height.max(1.0) * f64::from(scale)).round() as u32,
            scale,
            1.0,
        );
        host.update_visibility();
    }

    /// A PNG of the design: the visible viewport, or (`full_page`) the
    /// whole document, at the page's own scale (CSS px × the window's
    /// scale, whatever the pane's zoom), scaled down to fit `limits`.
    pub fn snapshot(
        &self,
        full_page: bool,
        limits: model::SnapshotLimits,
        done: SnapshotDone,
    ) -> u64 {
        let host = &self.0;
        let token = host.token();
        if !host.shown.get() {
            done(Err("No design has loaded yet.".into()));
            return u64::from(token);
        }
        host.capturing.set(host.capturing.get() + 1);
        host.update_visibility();
        host.route.captures.lock().unwrap().insert(
            token,
            Capture {
                zoom: host.zoom.get(),
                limits,
            },
        );
        host.snapshots.borrow_mut().insert(token, done);
        host.route
            .send(json!({ "cmd": "snapshot", "token": token, "full": full_page }));
        u64::from(token)
    }

    /// Give up on snapshot `id` (its caller stopped waiting).
    pub fn abandon_snapshot(&self, id: u64) {
        let host = &self.0;
        if host.snapshots.borrow_mut().remove(&(id as u32)).is_some() {
            host.capturing.set(host.capturing.get().saturating_sub(1));
            host.update_visibility();
        }
    }

    /// A PDF of the whole page: one page as tall as the document, at its
    /// CSS size, through GTK's print-to-file; a full-page snapshot in a PDF
    /// where that's unavailable.
    pub fn pdf(&self, done: SnapshotDone) {
        let host = self.0.clone();
        if !host.shown.get() {
            done(Err("No design has loaded yet.".into()));
            return;
        }
        let weak = Rc::downgrade(&host);
        host.evaluate(
            METRICS_JS,
            Some(Box::new(move |result| {
                let Some(host) = weak.upgrade() else {
                    done(Err("The design view closed.".into()));
                    return;
                };
                let metrics = result
                    .ok()
                    .flatten()
                    .and_then(|json| serde_json::from_str::<Value>(&json).ok());
                let width = metrics
                    .as_ref()
                    .and_then(|m| m["width"].as_f64())
                    .filter(|width| *width >= 1.0)
                    .unwrap_or(1280.0);
                let height = (metrics
                    .as_ref()
                    .and_then(|m| m["docHeight"].as_f64())
                    .unwrap_or(800.0)
                    .ceil()
                    + 1.0)
                    .clamp(1.0, MAX_CAPTURE_HEIGHT);
                host.print(PdfJob {
                    width,
                    height,
                    attempt: 0,
                    done,
                });
            })),
        );
    }

    /// An answer from the helper, matched to its caller.
    pub fn reply(&self, reply: Reply) {
        let host = &self.0;
        match reply {
            Reply::Eval { token, result } => {
                let completion = host.evaluations.borrow_mut().remove(&token);
                if let Some(completion) = completion {
                    completion(result);
                }
            }
            Reply::Snapshot { token, result } => {
                let done = host.snapshots.borrow_mut().remove(&token);
                if let Some(done) = done {
                    host.capturing.set(host.capturing.get().saturating_sub(1));
                    host.update_visibility();
                    done(result);
                }
            }
            Reply::Pdf { token, result } => {
                let Some(job) = host.pdfs.borrow_mut().remove(&token) else {
                    return;
                };
                match result {
                    Ok(pdf) if model::pdf_page_count(&pdf) > 1 => {
                        match model::taller_pdf_page(job.height, job.attempt) {
                            Some(height) => host.print(PdfJob {
                                height,
                                attempt: job.attempt + 1,
                                ..job
                            }),
                            None => (job.done)(Ok(pdf)),
                        }
                    }
                    Ok(pdf) => (job.done)(Ok(pdf)),
                    Err(error) => {
                        tracing::debug!(%error, "design PDF not printed; using a snapshot");
                        Host::snapshot_pdf(host, job);
                    }
                }
            }
            Reply::Cursor(style) => host.cursor.set(style),
        }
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

fn scroll_of(json: &str) -> Option<(f64, f64)> {
    let value: Value = serde_json::from_str(json).ok()?;
    Some((value["scrollX"].as_f64()?, value["scrollY"].as_f64()?))
}

impl Host {
    fn token(&self) -> u32 {
        let token = self.next_token.get();
        self.next_token.set(token.wrapping_add(1).max(1));
        token
    }

    /// Run `script` in the helper's world; string results only.
    fn evaluate(&self, script: &str, completion: Option<Completion>) {
        let token = match completion {
            Some(completion) => {
                let token = self.token();
                self.evaluations.borrow_mut().insert(token, completion);
                token
            }
            None => 0,
        };
        self.route
            .send(json!({ "cmd": "eval", "script": script, "token": token }));
    }

    fn set_mode(&self, mode: model::DesignMode) {
        self.evaluate(
            &format!("__halterioDesign.setMode(\"{}\")", mode.as_js()),
            None,
        );
    }

    fn print(&self, job: PdfJob) {
        let token = self.token();
        // Points: 72 per inch, 96 CSS px per inch.
        self.route.send(json!({
            "cmd": "pdf", "token": token,
            "width": job.width * 0.75, "height": job.height * 0.75,
        }));
        self.pdfs.borrow_mut().insert(token, job);
    }

    /// The PDF fallback: a full-page snapshot on one page of the CSS size.
    fn snapshot_pdf(host: &Rc<Host>, job: PdfJob) {
        let PdfJob { width, done, .. } = job;
        NativeDesign(host.clone()).snapshot(
            true,
            model::SnapshotLimits::FULL_PAGE,
            Box::new(move |result| {
                done(result.and_then(|png| {
                    let (pixels_wide, pixels_high) =
                        model::png_dimensions(&png).ok_or("The snapshot isn't a PNG.")?;
                    // As tall as the snapshot shows, at the page's CSS width.
                    let height = f64::from(pixels_high) * width / f64::from(pixels_wide.max(1));
                    model::image_pdf(&png, width * 0.75, height * 0.75)
                }))
            }),
        );
    }

    fn resize(&self, width: u32, height: u32, scale: f32, zoom: f64) {
        let size = (width.clamp(1, 8192), height.clamp(1, 8192), scale, zoom);
        if self.size.replace(Some(size)) != Some(size) {
            self.route.send(json!({
                "cmd": "resize", "width": size.0, "height": size.1,
                "scale": scale, "zoom": zoom,
            }));
        }
    }

    /// Place the page for a painted frame: `web` is where it shows
    /// (window points), `zoom` the page zoom that makes the layout width
    /// the preset's.
    fn sync(&self, web: Bounds<Pixels>, scale: f32, zoom: f64) {
        self.web.set(Some(web));
        self.scale.set(scale);
        let zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
        self.zoom.set(zoom);
        self.resize(
            (f32::from(web.size.width) * scale).round().max(1.0) as u32,
            (f32::from(web.size.height) * scale).round().max(1.0) as u32,
            scale,
            zoom,
        );
    }

    /// A page on screen renders and streams frames; one laid out off
    /// screen or being captured renders only; the rest are throttled.
    fn update_visibility(&self) {
        let visible = self.presentation.get() != Presentation::Hidden
            && self.shown.get()
            && !self.failed.get();
        let render = visible || self.staged.get() || self.capturing.get() > 0;
        let frames = self.presentation.get() != Presentation::Hidden && !self.failed.get();
        if self.visibility.replace(Some((render, frames))) != Some((render, frames)) {
            self.route.send(json!({
                "cmd": "visible", "render": u8::from(render), "frames": u8::from(frames),
            }));
        }
    }

    /// Take the newest frame, releasing the one it replaces.
    fn update_frame(&self, window: &mut Window) {
        self.route.frame_pending.store(false, Ordering::Release);
        if let Some(frame) = self.route.frame.lock().unwrap().take()
            && let Some((old, _)) = self.image.borrow_mut().replace(frame)
        {
            let _ = window.drop_image(old);
        }
    }

    fn pointer(
        &self,
        kind: &str,
        position: gpui::Point<Pixels>,
        button: Option<MouseButton>,
        modifiers: gpui::Modifiers,
    ) -> bool {
        let Some(web) = self.web.get() else {
            return false;
        };
        if self.presentation.get() != Presentation::Live || !self.shown.get() {
            return false;
        }
        match kind {
            "down" if !web.contains(&position) => return false,
            "down" => self.pressed.set(button),
            // Only the release of the press that began in the page.
            "up" if self.pressed.replace(None) != button => return false,
            _ => {}
        }
        let local = position - web.origin;
        let held = match (kind, button.or(self.pressed.get())) {
            ("move", Some(button)) => 1 << (mouse_button(button) + 7),
            _ => 0,
        };
        self.route.send(json!({
            "cmd": kind, "x": f32::from(local.x), "y": f32::from(local.y),
            "button": button.map(mouse_button).unwrap_or(0),
            "mods": modifiers_mask(modifiers) | held,
        }));
        true
    }

    fn key(&self, stroke: &gpui::Keystroke, down: bool) {
        let printable = stroke.key_char.as_deref().filter(|text| {
            text.chars().count() == 1
                && !text.chars().any(char::is_control)
                && !stroke.modifiers.control
                && !stroke.modifiers.platform
        });
        let key = match printable.unwrap_or(stroke.key.as_str()) {
            "enter" => "Return",
            "backspace" => "BackSpace",
            "delete" => "Delete",
            "escape" => "Escape",
            "tab" => "Tab",
            "left" => "Left",
            "right" => "Right",
            "up" => "Up",
            "down" => "Down",
            "home" => "Home",
            "end" => "End",
            "pageup" => "Page_Up",
            "pagedown" => "Page_Down",
            "space" => "space",
            key => key,
        };
        self.route.send(json!({
            "cmd": if down { "key_down" } else { "key_up" },
            "key": key, "text": printable.unwrap_or(""),
            "mods": modifiers_mask(stroke.modifiers),
        }));
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.route.send(json!({ "cmd": "close" }));
        if let Link::Ready(worker) = &*self.route.link.lock().unwrap() {
            worker.routes.lock().unwrap().remove(&self.route.id);
        }
    }
}

fn modifiers_mask(modifiers: gpui::Modifiers) -> u32 {
    u32::from(modifiers.shift)
        | (u32::from(modifiers.control) << 2)
        | (u32::from(modifiers.alt) << 3)
        | (u32::from(modifiers.platform) << 26)
}

fn mouse_button(button: MouseButton) -> u32 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
        MouseButton::Navigate(gpui::NavigationDirection::Back) => 8,
        MouseButton::Navigate(gpui::NavigationDirection::Forward) => 9,
    }
}

impl super::DesignView {
    /// The page's latest frame, painted by GPUI where the page goes; the
    /// pointer and keyboard that reach it are forwarded to the helper.
    pub(super) fn linux_page(
        &self,
        body: gpui::Stateful<gpui::Div>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use gpui::prelude::*;
        let Some(native) = &self.native else {
            return body;
        };
        let host = native.0.clone();
        host.update_frame(window);
        let image = host
            .image
            .borrow()
            .clone()
            .filter(|_| host.shown.get() && !host.failed.get() && self.presented());
        let geometry = self.geometry.clone();
        let viewport = self.viewport;
        let entity = cx.entity().downgrade();
        let cursor = match self.mode {
            model::DesignMode::Comment => CursorStyle::Crosshair,
            _ => host.cursor.get(),
        };
        let sync = host.clone();
        let body = body.track_focus(&self.focus).cursor(cursor).child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let mask = window.content_mask().bounds;
                    let layout = model::viewport_layout(f32::from(bounds.size.width), viewport);
                    let mut web = bounds;
                    web.size.width = gpui::px(layout.width);
                    web.origin.x = bounds.origin.x + (bounds.size.width - web.size.width) / 2.0;
                    geometry.set(Some(super::PageGeometry {
                        web,
                        area: bounds.intersect(&mask),
                        zoom: layout.zoom,
                    }));
                    sync.sync(web, window.scale_factor(), layout.zoom);
                    // A drag that began in the page keeps extending its
                    // selection outside it.
                    let capture = entity.clone();
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble
                            && !web.contains(&event.position)
                            && !cx.has_active_drag()
                        {
                            let _ = capture.update(cx, |this, _| {
                                if let Some(native) = &this.native
                                    && native.0.pressed.get().is_some()
                                {
                                    native.0.pointer(
                                        "move",
                                        event.position,
                                        event.pressed_button,
                                        event.modifiers,
                                    );
                                }
                            });
                        }
                    });
                    if let Some((image, scale)) = &image {
                        let size = image.size(0);
                        // The last frame keeps its scale while WebKit
                        // reflows; clipping never stretches the page.
                        let bounds = Bounds::new(
                            web.origin,
                            gpui::size(
                                gpui::px(size.width.0 as f32 / scale),
                                gpui::px(size.height.0 as f32 / scale),
                            ),
                        );
                        window.with_content_mask(
                            Some(gpui::ContentMask { bounds: web }),
                            |window| {
                                let _ = window.paint_image(
                                    bounds,
                                    gpui::Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            },
                        );
                    }
                    let _ = cx;
                },
            )
            .absolute()
            .inset_0(),
        );
        let mut body = body;
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            body = body
                .on_mouse_down(
                    button,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if cx.has_active_drag() {
                            return;
                        }
                        if let Some(native) = &this.native
                            && native.0.pointer(
                                "down",
                                event.position,
                                Some(event.button),
                                event.modifiers,
                            )
                        {
                            window.focus(&this.focus, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                        if let Some(native) = &this.native
                            && native.0.pointer(
                                "up",
                                event.position,
                                Some(event.button),
                                event.modifiers,
                            )
                        {
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_mouse_up_out(
                    button,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, _| {
                        if let Some(native) = &this.native {
                            native.0.pointer(
                                "up",
                                event.position,
                                Some(event.button),
                                event.modifiers,
                            );
                        }
                    }),
                );
        }
        body.on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            if !cx.has_active_drag()
                && let Some(native) = &this.native
            {
                native.0.pointer(
                    "move",
                    event.position,
                    event.pressed_button,
                    event.modifiers,
                );
            }
        }))
        .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
            let Some(native) = &this.native else { return };
            let Some(web) = native
                .0
                .web
                .get()
                .filter(|web| web.contains(&event.position))
            else {
                return;
            };
            let delta = event.delta.pixel_delta(gpui::px(16.));
            let local = event.position - web.origin;
            native.0.route.send(json!({
                "cmd": "scroll", "x": f32::from(local.x), "y": f32::from(local.y),
                "dx": -f32::from(delta.x) / 40., "dy": -f32::from(delta.y) / 40.,
                "mods": modifiers_mask(event.modifiers),
            }));
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            if !this.focus.is_focused(window) || !this.presented() {
                return;
            }
            let Some(native) = &this.native else { return };
            let stroke = &event.keystroke;
            // The page's clipboard goes through GPUI's.
            if stroke.modifiers.control && !stroke.modifiers.alt {
                match stroke.key.as_str() {
                    "c" | "x" => {
                        native.0.route.send(json!({
                            "cmd": if stroke.key == "c" { "copy" } else { "cut" },
                        }));
                        cx.stop_propagation();
                        return;
                    }
                    "v" => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            native.0.route.send(json!({ "cmd": "text", "text": text }));
                        }
                        cx.stop_propagation();
                        return;
                    }
                    _ => {}
                }
            }
            native.0.key(stroke, true);
            cx.stop_propagation();
        }))
        .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
            if this.focus.is_focused(window)
                && let Some(native) = &this.native
            {
                native.0.key(&event.keystroke, false);
                cx.stop_propagation();
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_carry_a_token_and_a_status() {
        let mut ok = 7u32.to_le_bytes().to_vec();
        ok.push(0);
        ok.extend(b"\x89PNG");
        assert_eq!(token_reply(&ok), Some((7, Ok(b"\x89PNG".to_vec()))));
        let mut error = 9u32.to_le_bytes().to_vec();
        error.push(1);
        error.extend("no display".as_bytes());
        assert_eq!(token_reply(&error), Some((9, Err("no display".into()))));
        assert_eq!(token_reply(b"\x01\x00"), None);
    }

    #[test]
    fn only_a_page_asks_the_helper_for_its_policy() {
        let design = create_command("chat", &ViewPolicy::Design).unwrap();
        assert!(design.get("policy").is_none());
        let page = create_command(
            model::PAGE_CHAT,
            &ViewPolicy::Page {
                world_script: "theme()".into(),
                offscreen: false,
            },
        )
        .unwrap();
        assert_eq!(page["cmd"], "create");
        assert_eq!(
            page["policy"]["page"],
            "halterio-design://html-page/designs/index.html"
        );
        assert_eq!(page["policy"]["worldScript"], "theme()");
        assert_eq!(page["policy"]["pageScript"], model::PAGE_WORLD_SCRIPT);
    }

    #[test]
    fn not_found_answers_carry_the_request() {
        use base64::Engine as _;
        let answer = not_found(12);
        assert_eq!(answer["req"], 12);
        assert_eq!(answer["status"], 404);
        let body = base64::engine::general_purpose::STANDARD
            .decode(answer["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(body, b"Not found");
    }
}
