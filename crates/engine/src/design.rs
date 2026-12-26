//! Design canvas broker (docs/design/design-canvas.md §5).
//!
//! Agents write designs as HTML files under `designs/` in their checkout and
//! drive the Design surface through `halterio mcp`'s `design_*` tools. The
//! engine sits between the two:
//!
//! - [`read_asset`] serves a checkout file to the surface's
//!   `halterio-design://` scheme handler (`ReadDesignAsset`). It is the one
//!   relay-forwardable method, so a remote device's checkout renders the same
//!   way as a local one.
//! - [`DesignBroker`] carries `open` and `screenshot` requests from the MCP
//!   server to whichever UI subscribed to `WatchDesignRequests`, correlates
//!   the UI's `DesignRespond`, and keeps what the surface reports
//!   (`DesignReport`): each chat's console since its last load and the
//!   element the user last picked. Local only: the relay refuses these
//!   methods ([`refuse_over_relay`]), like Computer Use.

use std::collections::{HashMap, VecDeque};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

/// Largest file `ReadDesignAsset` returns (images, video, audio, fonts) and
/// `WriteDesignExport` writes.
pub const MAX_ASSET_BYTES: u64 = 25 * 1024 * 1024;
/// Largest non-media file `ReadDesignAsset` returns (HTML, CSS, scripts,
/// JSON, anything else).
pub const MAX_TEXT_ASSET_BYTES: u64 = 5 * 1024 * 1024;
/// The folder `ReadDesignAsset` serves from (docs/design/design-canvas.md §3).
pub const DESIGNS_DIR: &str = "designs";
/// Chats whose console and selection the broker remembers; the least
/// recently used go first.
pub const TRACKED_CHATS: usize = 64;
/// Console entries kept per chat; the oldest go first.
pub const CONSOLE_CAPACITY: usize = 200;
/// How long a screenshot waits for the UI.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(20);
/// Console text is for a model to read: long messages and stacks are cut.
const MAX_MESSAGE_CHARS: usize = 2_000;
const MAX_STACK_CHARS: usize = 4_000;
/// Narrowest and widest layout width a viewport may ask for (CSS px).
pub const MIN_VIEWPORT_WIDTH: u32 = 240;
pub const MAX_VIEWPORT_WIDTH: u32 = 3_840;
/// Narrowest and widest width `html_preview` renders a page at (CSS px).
pub const MIN_PAGE_WIDTH: u32 = 240;
pub const MAX_PAGE_WIDTH: u32 = 1_600;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DesignError {
    #[error("Open Halterio to render designs")]
    NoHost,
    #[error("The Design surface did not answer in time")]
    TimedOut,
    /// The surface answered with an error.
    #[error("{0}")]
    Host(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    /// The file, and the limit in MiB.
    #[error("{0} is larger than {1} MiB")]
    TooLarge(String, u64),
    #[error("{0}")]
    Io(String),
}

// ---- assets ------------------------------------------------------------------

/// A checkout file for the Design surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// `path` as a checkout-relative path: `/`- or `\`-separated, `.` segments
/// dropped. Absolute paths, drive prefixes and `..` are refused. Returns the
/// path and its `/`-joined spelling.
pub fn normalize_path(path: &str) -> Result<(PathBuf, String), DesignError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(DesignError::Invalid("A design path is required".into()));
    }
    if trimmed.contains('\0') {
        return Err(DesignError::Invalid("The path contains a NUL byte".into()));
    }
    if trimmed.starts_with(['/', '\\']) || Path::new(trimmed).is_absolute() {
        return Err(DesignError::Invalid(format!(
            "{trimmed} is absolute; use a path relative to the checkout, like designs/home.html"
        )));
    }
    let mut segments = Vec::new();
    for segment in trimmed.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                return Err(DesignError::Invalid(format!(
                    "{trimmed} leaves the checkout; `..` is not allowed"
                )));
            }
            other => {
                let mut components = Path::new(other).components();
                if other.contains(':')
                    || !matches!(
                        (components.next(), components.next()),
                        (Some(Component::Normal(_)), None)
                    )
                {
                    return Err(DesignError::Invalid(format!(
                        "{trimmed} is not a checkout-relative path"
                    )));
                }
                segments.push(other);
            }
        }
    }
    if segments.is_empty() {
        return Err(DesignError::Invalid("A design path is required".into()));
    }
    let joined = segments.join("/");
    Ok((segments.iter().collect(), joined))
}

/// The real path of the file `path` names inside `root`. Symlinks are
/// followed, and the target must still be inside `root`.
pub fn resolve_in(root: &Path, path: &str) -> Result<(PathBuf, String), DesignError> {
    let (relative, display) = normalize_path(path)?;
    let root = std::fs::canonicalize(root)
        .map_err(|error| DesignError::Io(format!("The checkout is unavailable: {error}")))?;
    let real = match std::fs::canonicalize(root.join(&relative)) {
        Ok(real) => real,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(DesignError::NotFound(format!(
                "{display} does not exist in the checkout"
            )));
        }
        Err(error) => return Err(DesignError::Io(format!("{display}: {error}"))),
    };
    if !real.starts_with(&root) {
        return Err(DesignError::Invalid(format!(
            "{display} points outside the checkout"
        )));
    }
    if !real.is_file() {
        return Err(DesignError::NotFound(format!("{display} is not a file")));
    }
    Ok((real, display))
}

/// Whether a normalised path (`designs/a.html`) is one the Design view may
/// read: under `designs/`, and no segment hidden (starting with `.`, which
/// also keeps `.git`, `.env` and temp files out).
pub fn is_servable(display: &str) -> bool {
    display.split('/').next() == Some(DESIGNS_DIR)
        && display.len() > DESIGNS_DIR.len() + 1
        && display.split('/').all(|segment| !segment.starts_with('.'))
}

/// [`resolve_in`] for a file the Design view may load: the path must be
/// under `designs/` with no hidden segment, and so must the file it really
/// is once links are followed (`designs/` itself must be a real folder in
/// the checkout, not a link elsewhere).
pub fn resolve_design(root: &Path, path: &str) -> Result<(PathBuf, String), DesignError> {
    let (_, display) = normalize_path(path)?;
    let outside = || {
        DesignError::Invalid(format!(
            "{display} is outside designs/; the Design view only loads files under designs/ \
             (and none whose name starts with a dot)"
        ))
    };
    if !is_servable(&display) {
        return Err(outside());
    }
    let (real, display) = resolve_in(root, &display)?;
    let root = std::fs::canonicalize(root)
        .map_err(|error| DesignError::Io(format!("The checkout is unavailable: {error}")))?;
    let relative = real
        .strip_prefix(&root)
        .ok()
        .and_then(|relative| relative.to_str())
        .map(|relative| relative.replace('\\', "/"));
    match relative {
        Some(relative) if is_servable(&relative) => Ok((real, display)),
        _ => Err(outside()),
    }
}

/// Images, video, audio and fonts may be up to [`MAX_ASSET_BYTES`]; the rest
/// up to [`MAX_TEXT_ASSET_BYTES`].
fn asset_limit(mime: &str) -> u64 {
    if ["image/", "video/", "audio/", "font/"]
        .iter()
        .any(|prefix| mime.starts_with(prefix))
    {
        MAX_ASSET_BYTES
    } else {
        MAX_TEXT_ASSET_BYTES
    }
}

fn mib(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// Read `path` from the checkout at `root` for the Design view (blocking):
/// only files under `designs/` ([`resolve_design`]), within the size limit
/// for their type.
pub fn read_asset(root: &Path, path: &str) -> Result<Asset, DesignError> {
    let (real, display) = resolve_design(root, path)?;
    let mime = mime_for(&real);
    let limit = asset_limit(mime);
    let io = |error: std::io::Error| DesignError::Io(format!("{display}: {error}"));
    let file = std::fs::File::open(&real).map_err(io)?;
    if file.metadata().map_err(io)?.len() > limit {
        return Err(DesignError::TooLarge(display, mib(limit)));
    }
    let mut bytes = Vec::new();
    // The file may grow between the size check and the read.
    file.take(limit + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(DesignError::TooLarge(display, mib(limit)));
    }
    Ok(Asset { mime, bytes })
}

/// Write `bytes` to a new temp file next to `target` and move it over
/// `target`. The temp is named like the workspace writer's
/// (`.halterio-save-<uuid>.tmp`, which the checkout watcher ignores) and
/// created exclusively, so a link planted under that name isn't followed.
fn replace_atomically(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let directory = target
        .parent()
        .ok_or_else(|| std::io::Error::other("no parent folder"))?;
    let temp = directory.join(format!(".halterio-save-{}.tmp", uuid::Uuid::new_v4()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
    if let Err(error) = written.and_then(|()| std::fs::rename(&temp, target)) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Where exports go: `designs/exports/<name>.png|pdf`.
pub const EXPORTS_DIR: &str = "designs/exports";

/// Write an export of a design (`WriteDesignExport`, blocking): `path` must
/// name a `.png` or `.pdf` directly in `designs/exports/` (created if
/// missing), at most [`MAX_ASSET_BYTES`]. The folders on the way must be real
/// directories inside `root`, not links out of it; an existing export of the
/// same name is replaced atomically. Returns the normalised path.
pub fn write_export(root: &Path, path: &str, bytes: &[u8]) -> Result<String, DesignError> {
    let (_, display) = normalize_path(path)?;
    let name = display
        .strip_prefix(EXPORTS_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|name| !name.contains('/') && !name.starts_with('.'))
        .ok_or_else(|| {
            DesignError::Invalid(format!("Exports go in {EXPORTS_DIR}/, not {display}"))
        })?;
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(extension.as_deref(), Some("png" | "pdf")) {
        return Err(DesignError::Invalid(format!(
            "{display}: exports are .png or .pdf files"
        )));
    }
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(DesignError::TooLarge(display, mib(MAX_ASSET_BYTES)));
    }
    let io = |error: std::io::Error| DesignError::Io(format!("{display}: {error}"));
    let root = std::fs::canonicalize(root)
        .map_err(|error| DesignError::Io(format!("The checkout is unavailable: {error}")))?;
    let mut directory = root.clone();
    for segment in EXPORTS_DIR.split('/') {
        directory.push(segment);
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(DesignError::Invalid(format!(
                    "{} is not a folder in the checkout",
                    directory
                        .strip_prefix(&root)
                        .unwrap_or(&directory)
                        .display()
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&directory).map_err(io)?;
            }
            Err(error) => return Err(io(error)),
        }
    }
    let target = directory.join(name);
    if std::fs::symlink_metadata(&target).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(DesignError::Invalid(format!("{display} is not a file")));
    }
    replace_atomically(&target, bytes).map_err(io)?;
    Ok(display)
}

/// The project canvas (docs/design/design-canvas.md §9): which designs the
/// Design surface's board shows, and where. One per checkout.
pub const CANVAS_PATH: &str = "designs/canvas.json";
/// Largest canvas file `WriteDesignCanvas` writes.
pub const MAX_CANVAS_BYTES: usize = 1024 * 1024;

/// What became of a `WriteDesignCanvas`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasWrite {
    /// False when the file wasn't what the caller expected (nothing written).
    pub written: bool,
    /// The file's content hash now (`None`: it doesn't exist).
    pub hash: Option<String>,
}

/// The content hash `WriteDesignCanvas` compares: SHA-256 of the bytes, hex.
pub fn canvas_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Write the project canvas (`WriteDesignCanvas`, blocking): `text` replaces
/// `designs/canvas.json` if the file still is what the caller read,
/// `expected` being the [`canvas_hash`] of its bytes, or `None` for "doesn't
/// exist yet", so an agent's edit in between is never overwritten (the
/// answer says `written: false` with the current hash). The text must be a
/// JSON object of at most [`MAX_CANVAS_BYTES`]. `designs/` must be a real
/// folder in the checkout (created if missing) and the canvas a regular
/// file, not a link; it's replaced atomically. Writes from this engine are
/// serialised; an agent writing at the same instant can still race the
/// final rename.
pub fn write_canvas(
    root: &Path,
    text: &str,
    expected: Option<&str>,
) -> Result<CanvasWrite, DesignError> {
    static LOCK: Mutex<()> = Mutex::new(());
    if text.len() > MAX_CANVAS_BYTES {
        return Err(DesignError::Invalid(format!(
            "{CANVAS_PATH} is larger than 1 MiB"
        )));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(_)) => {}
        Ok(_) => {
            return Err(DesignError::Invalid(format!(
                "{CANVAS_PATH} must be a JSON object"
            )));
        }
        Err(error) => {
            return Err(DesignError::Invalid(format!(
                "{CANVAS_PATH} isn't valid JSON: {error}"
            )));
        }
    }
    let io = |error: std::io::Error| DesignError::Io(format!("{CANVAS_PATH}: {error}"));
    let root = std::fs::canonicalize(root)
        .map_err(|error| DesignError::Io(format!("The checkout is unavailable: {error}")))?;
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let directory = root.join(model_dir());
    match std::fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(DesignError::Invalid(
                "designs is not a folder in the checkout".into(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&directory).map_err(io)?;
        }
        Err(error) => return Err(io(error)),
    }
    let target = directory.join("canvas.json");
    let current = match std::fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_file() => {
            if metadata.len() > MAX_CANVAS_BYTES as u64 * 4 {
                return Err(DesignError::TooLarge(
                    CANVAS_PATH.into(),
                    mib(MAX_CANVAS_BYTES as u64 * 4),
                ));
            }
            Some(canvas_hash(&std::fs::read(&target).map_err(io)?))
        }
        Ok(_) => {
            return Err(DesignError::Invalid(format!("{CANVAS_PATH} is not a file")));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io(error)),
    };
    if current.as_deref() != expected {
        return Ok(CanvasWrite {
            written: false,
            hash: current,
        });
    }
    replace_atomically(&target, text.as_bytes()).map_err(io)?;
    Ok(CanvasWrite {
        written: true,
        hash: Some(canvas_hash(text.as_bytes())),
    })
}

fn model_dir() -> &'static str {
    CANVAS_PATH
        .rsplit_once('/')
        .map(|(directory, _)| directory)
        .unwrap_or("designs")
}

/// The MIME type for a design asset, from its extension.
pub fn mime_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "ico" => "image/x-icon",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

// ---- requests ----------------------------------------------------------------

/// The layout width a design is shown at: a preset or CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, try_from = "Value")]
pub enum Viewport {
    Preset(ViewportPreset),
    Width(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewportPreset {
    Fit,
    Desktop,
    Tablet,
    Mobile,
}

impl TryFrom<Value> for Viewport {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, String> {
        let invalid = || {
            format!(
                "viewport must be fit, desktop, tablet, mobile or a width from \
                 {MIN_VIEWPORT_WIDTH} to {MAX_VIEWPORT_WIDTH} CSS px"
            )
        };
        let width = match &value {
            Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                "fit" => return Ok(Viewport::Preset(ViewportPreset::Fit)),
                "desktop" => return Ok(Viewport::Preset(ViewportPreset::Desktop)),
                "tablet" => return Ok(Viewport::Preset(ViewportPreset::Tablet)),
                "mobile" => return Ok(Viewport::Preset(ViewportPreset::Mobile)),
                other => other
                    .trim_end_matches("px")
                    .parse::<f64>()
                    .map_err(|_| invalid())?,
            },
            Value::Number(number) => number.as_f64().ok_or_else(invalid)?,
            _ => return Err(invalid()),
        };
        if !(f64::from(MIN_VIEWPORT_WIDTH)..=f64::from(MAX_VIEWPORT_WIDTH)).contains(&width) {
            return Err(invalid());
        }
        Ok(Viewport::Width(width.round() as u32))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestKind {
    Open,
    Screenshot,
    /// Render a page (docs/design/inline-html.md §2), answered with
    /// `contentHeight` and `console` on top of the image.
    HtmlPreview,
}

/// One item of the `WatchDesignRequests` stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignRequest {
    pub request_id: String,
    pub chat_id: String,
    pub kind: RequestKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_page: Option<bool>,
    /// `open`: show the project canvas (§9) rather than the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<bool>,
    /// `htmlPreview`: the final page, its assets inlined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// `htmlPreview`: CSS px, within [`MIN_PAGE_WIDTH`] and
    /// [`MAX_PAGE_WIDTH`]. Absent: the transcript's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// `htmlPreview`: `light` or `dark`. Absent: the app's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<String>,
}

/// `DesignRespond`'s params: the UI's answer to one request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignResponse {
    pub request_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `htmlPreview`: the whole page, in CSS px.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_height: Option<f32>,
    /// `htmlPreview`: what the page logged while it rendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console: Option<Vec<PageConsoleEntry>>,
}

/// `DesignScreenshot`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub mime: String,
    pub base64: String,
    pub width: u32,
    pub height: u32,
}

/// One line of a page's console in `html_preview`. It comes from the page, so
/// it's untrusted input to the agent, like `design_console`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageConsoleEntry {
    pub level: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// `PreviewHtml`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PagePreview {
    pub mime: String,
    pub base64: String,
    pub width: u32,
    pub height: u32,
    /// The whole page, in CSS px, however much of it the image shows.
    pub content_height: u32,
    pub console: Vec<PageConsoleEntry>,
}

// ---- reports -----------------------------------------------------------------

/// One console message or uncaught error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleEntry {
    /// `log`, `info`, `warn`, `error` or `debug`.
    pub level: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    /// An uncaught error rather than a `console.*` call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uncaught: bool,
    /// Unix milliseconds, stamped by the engine.
    pub at: u64,
}

/// `DesignConsole`'s result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleSnapshot {
    pub entries: Vec<ConsoleEntry>,
    /// The last `loaded` report: `{path, title, width, height}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Value>,
}

/// `DesignReport`'s params; the fields after `kind` depend on it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub chat_id: String,
    pub kind: String,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct ConsoleReport {
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    stack: Option<String>,
}

#[derive(Default)]
struct ChatState {
    console: VecDeque<ConsoleEntry>,
    page: Option<Value>,
    selection: Option<Value>,
    /// When the chat was last reported on or asked about (a tick of
    /// [`Chats::clock`]), for evicting the least recently used.
    used: u64,
}

/// What the broker remembers per chat, for at most [`TRACKED_CHATS`] chats.
#[derive(Default)]
struct Chats {
    states: HashMap<String, ChatState>,
    clock: u64,
}

impl Chats {
    /// The chat's state, created if needed (evicting the least recently
    /// used chat when that makes too many).
    fn entry(&mut self, chat_id: &str) -> &mut ChatState {
        self.clock += 1;
        if !self.states.contains_key(chat_id) && self.states.len() >= TRACKED_CHATS {
            let oldest = self
                .states
                .iter()
                .min_by_key(|(_, state)| state.used)
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.states.remove(&oldest);
            }
        }
        let state = self.states.entry(chat_id.to_string()).or_default();
        state.used = self.clock;
        state
    }

    fn get_mut(&mut self, chat_id: &str) -> Option<&mut ChatState> {
        self.clock += 1;
        let clock = self.clock;
        let state = self.states.get_mut(chat_id)?;
        state.used = clock;
        Some(state)
    }
}

// ---- broker ------------------------------------------------------------------

pub struct DesignBroker {
    requests: broadcast::Sender<DesignRequest>,
    pending: Mutex<HashMap<String, oneshot::Sender<DesignResponse>>>,
    chats: Mutex<Chats>,
    timeout: Duration,
}

/// The process-wide broker: the MCP server and the UI reach it through
/// different RPC connections.
pub fn service() -> &'static Arc<DesignBroker> {
    static SERVICE: OnceLock<Arc<DesignBroker>> = OnceLock::new();
    SERVICE.get_or_init(|| Arc::new(DesignBroker::new(RESPONSE_TIMEOUT)))
}

/// Removes a request's slot when its caller stops waiting.
struct PendingSlot<'a> {
    broker: &'a DesignBroker,
    request_id: String,
}

impl Drop for PendingSlot<'_> {
    fn drop(&mut self) {
        self.broker.pending.lock().unwrap().remove(&self.request_id);
    }
}

impl DesignBroker {
    pub fn new(timeout: Duration) -> Self {
        DesignBroker {
            requests: broadcast::channel(64).0,
            pending: Mutex::new(HashMap::new()),
            chats: Mutex::new(Chats::default()),
            timeout,
        }
    }

    /// A UI hosting Design surfaces: every request from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<DesignRequest> {
        self.requests.subscribe()
    }

    pub fn has_host(&self) -> bool {
        self.requests.receiver_count() > 0
    }

    fn send(&self, request: DesignRequest) -> Result<(), DesignError> {
        self.requests
            .send(request)
            .map(drop)
            .map_err(|_| DesignError::NoHost)
    }

    fn request_id() -> String {
        format!("design-{}", uuid::Uuid::new_v4().simple())
    }

    /// Show `path` in the chat's Design surface. Does not wait for the UI.
    pub fn open(
        &self,
        chat_id: &str,
        path: String,
        viewport: Option<Viewport>,
    ) -> Result<(), DesignError> {
        self.send(DesignRequest {
            request_id: Self::request_id(),
            chat_id: chat_id.into(),
            kind: RequestKind::Open,
            path: Some(path),
            viewport,
            full_page: None,
            canvas: None,
            html: None,
            width: None,
            appearance: None,
        })
    }

    /// Show the chat's project canvas (`design_open {canvas: true}`), with
    /// `path` (if any) as the design Page mode shows.
    pub fn open_canvas(
        &self,
        chat_id: &str,
        path: Option<String>,
        viewport: Option<Viewport>,
    ) -> Result<(), DesignError> {
        self.send(DesignRequest {
            request_id: Self::request_id(),
            chat_id: chat_id.into(),
            kind: RequestKind::Open,
            path,
            viewport,
            full_page: None,
            canvas: Some(true),
            html: None,
            width: None,
            appearance: None,
        })
    }

    /// Render a design (the open one without `path`) and wait for the image.
    pub async fn screenshot(
        &self,
        chat_id: &str,
        path: Option<String>,
        viewport: Option<Viewport>,
        full_page: bool,
    ) -> Result<Screenshot, DesignError> {
        let response = self
            .ask(DesignRequest {
                request_id: Self::request_id(),
                chat_id: chat_id.into(),
                kind: RequestKind::Screenshot,
                path,
                viewport,
                full_page: Some(full_page),
                canvas: None,
                html: None,
                width: None,
                appearance: None,
            })
            .await?;
        if !response.ok {
            return Err(DesignError::Host(response.error.unwrap_or_else(|| {
                "The Design surface could not render the design".into()
            })));
        }
        match (response.base64, response.width, response.height) {
            (Some(base64), Some(width), Some(height)) if !base64.is_empty() => Ok(Screenshot {
                mime: response.mime.unwrap_or_else(|| "image/png".into()),
                base64,
                width,
                height,
            }),
            _ => Err(DesignError::Host(
                "The Design surface answered without an image".into(),
            )),
        }
    }

    /// Render a page and wait for the picture (`html_preview`). The page is
    /// the agent's and the console is the page's, so neither is kept here.
    pub async fn preview_html(
        &self,
        chat_id: &str,
        html: String,
        width: Option<u32>,
        appearance: Option<String>,
    ) -> Result<PagePreview, DesignError> {
        let response = self
            .ask(DesignRequest {
                request_id: Self::request_id(),
                chat_id: chat_id.into(),
                kind: RequestKind::HtmlPreview,
                path: None,
                viewport: None,
                full_page: None,
                canvas: None,
                html: Some(html),
                width,
                appearance,
            })
            .await?;
        if !response.ok {
            return Err(DesignError::Host(response.error.unwrap_or_else(|| {
                "The page could not be rendered".into()
            })));
        }
        match (
            response.base64,
            response.width,
            response.height,
            response.content_height,
        ) {
            (Some(base64), Some(width), Some(height), Some(content_height))
                if !base64.is_empty() =>
            {
                Ok(PagePreview {
                    mime: response.mime.unwrap_or_else(|| "image/png".into()),
                    base64,
                    width,
                    height,
                    content_height: content_height.ceil() as u32,
                    console: bound_page_console(response.console.unwrap_or_default()),
                })
            }
            _ => Err(DesignError::Host(
                "The preview answered without an image".into(),
            )),
        }
    }

    /// Send a request and wait for the UI's answer.
    async fn ask(&self, request: DesignRequest) -> Result<DesignResponse, DesignError> {
        if !self.has_host() {
            return Err(DesignError::NoHost);
        }
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(request.request_id.clone(), tx);
        let _slot = PendingSlot {
            broker: self,
            request_id: request.request_id.clone(),
        };
        self.send(request)?;
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) | Err(_) => Err(DesignError::TimedOut),
        }
    }

    /// The UI's answer. The first answer to a request wins; later or unknown
    /// ones are ignored.
    pub fn respond(&self, response: DesignResponse) {
        let waiter = self.pending.lock().unwrap().remove(&response.request_id);
        if let Some(waiter) = waiter {
            let _ = waiter.send(response);
        }
    }

    /// Record what the surface reported for a chat.
    pub fn report(&self, report: Report) -> Result<(), DesignError> {
        let Report {
            chat_id,
            kind,
            mut rest,
        } = report;
        let parse_entry = |rest: serde_json::Map<String, Value>| {
            serde_json::from_value::<ConsoleReport>(Value::Object(rest))
                .map_err(|error| DesignError::Invalid(format!("bad {kind} report: {error}")))
        };
        match kind.as_str() {
            "console" | "error" => {
                let uncaught = kind == "error";
                let entry = parse_entry(rest)?;
                let level = if uncaught {
                    "error"
                } else {
                    match entry
                        .level
                        .as_deref()
                        .map(str::to_ascii_lowercase)
                        .as_deref()
                    {
                        Some("info") => "info",
                        Some("warn" | "warning") => "warn",
                        Some("error") => "error",
                        Some("debug" | "trace") => "debug",
                        _ => "log",
                    }
                };
                self.push_console(
                    &chat_id,
                    ConsoleEntry {
                        level: level.into(),
                        message: truncate(entry.message, MAX_MESSAGE_CHARS),
                        source: entry.source,
                        line: entry.line,
                        stack: entry.stack.map(|stack| truncate(stack, MAX_STACK_CHARS)),
                        uncaught,
                        at: now_ms(),
                    },
                );
            }
            "loaded" => {
                let mut chats = self.chats.lock().unwrap();
                let state = chats.entry(&chat_id);
                state.console.clear();
                state.page = Some(Value::Object(rest));
            }
            "selection" => {
                // `{selection: {...}}`, or the picked element's fields inline.
                let selection = match rest.remove("selection") {
                    Some(selection) => selection,
                    None if rest.is_empty() => Value::Null,
                    None => Value::Object(rest),
                };
                let mut chats = self.chats.lock().unwrap();
                chats.entry(&chat_id).selection = (!selection.is_null()).then_some(selection);
            }
            other => {
                return Err(DesignError::Invalid(format!(
                    "unknown design report kind: {other}"
                )));
            }
        }
        Ok(())
    }

    fn push_console(&self, chat_id: &str, entry: ConsoleEntry) {
        let mut chats = self.chats.lock().unwrap();
        let console = &mut chats.entry(chat_id).console;
        while console.len() >= CONSOLE_CAPACITY {
            console.pop_front();
        }
        console.push_back(entry);
    }

    /// The chat's console since its last load; `clear` empties it after
    /// reading.
    pub fn console(&self, chat_id: &str, clear: bool) -> ConsoleSnapshot {
        let mut chats = self.chats.lock().unwrap();
        let Some(state) = chats.get_mut(chat_id) else {
            return ConsoleSnapshot::default();
        };
        let entries = if clear {
            state.console.drain(..).collect()
        } else {
            state.console.iter().cloned().collect()
        };
        ConsoleSnapshot {
            entries,
            page: state.page.clone(),
        }
    }

    /// The element the user last picked in the chat's design.
    pub fn selection(&self, chat_id: &str) -> Option<Value> {
        self.chats
            .lock()
            .unwrap()
            .get_mut(chat_id)
            .and_then(|state| state.selection.clone())
    }

    /// The design the chat's surface last loaded (`loaded`'s `path`, if
    /// it's an HTML file), for a screenshot that names none after the UI
    /// restarted. Unchecked: the caller resolves it before using it.
    pub fn last_path(&self, chat_id: &str) -> Option<String> {
        self.chats
            .lock()
            .unwrap()
            .get_mut(chat_id)
            .and_then(|state| {
                state
                    .page
                    .as_ref()?
                    .get("path")?
                    .as_str()
                    .map(str::to_owned)
            })
            .filter(|path| {
                let lower = path.to_ascii_lowercase();
                lower.ends_with(".html") || lower.ends_with(".htm")
            })
    }

    /// Forget a chat's console, page and selection (the chat was deleted).
    pub fn forget_chat(&self, chat_id: &str) {
        self.chats.lock().unwrap().states.remove(chat_id);
    }
}

fn truncate(mut text: String, max_chars: usize) -> String {
    if let Some((index, _)) = text.char_indices().nth(max_chars) {
        text.truncate(index);
        text.push('…');
    }
    text
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// A page's console as a model reads it: the newest [`CONSOLE_CAPACITY`]
/// lines, each cut like any other console line.
fn bound_page_console(mut console: Vec<PageConsoleEntry>) -> Vec<PageConsoleEntry> {
    console.drain(..console.len().saturating_sub(CONSOLE_CAPACITY));
    for entry in &mut console {
        entry.message = truncate(std::mem::take(&mut entry.message), MAX_MESSAGE_CHARS);
        entry.source = entry.source.take().map(|source| truncate(source, MAX_MESSAGE_CHARS));
    }
    console
}

// ---- routing -----------------------------------------------------------------

/// Every design RPC, including the forwardable `ReadDesignAsset`,
/// `WriteDesignExport` and `WriteDesignCanvas`.
pub fn is_method(method: &str) -> bool {
    method == halterio_rpc::methods::READ_DESIGN_ASSET
        || method == halterio_rpc::methods::WRITE_DESIGN_EXPORT
        || method == halterio_rpc::methods::WRITE_DESIGN_CANVAS
        || is_broker_method(method)
}

/// The broker RPCs: local only.
pub fn is_broker_method(method: &str) -> bool {
    use halterio_rpc::methods;
    matches!(
        method,
        methods::DESIGN_OPEN
            | methods::DESIGN_SCREENSHOT
            | methods::DESIGN_CONSOLE
            | methods::DESIGN_SELECTION
            | methods::WATCH_DESIGN_REQUESTS
            | methods::DESIGN_RESPOND
            | methods::DESIGN_REPORT
    )
}

/// The inline-page RPCs (docs/design/inline-html.md): local only, like the
/// broker, whose `htmlPreview` kind one of them uses.
pub fn is_page_method(method: &str) -> bool {
    use halterio_rpc::methods;
    matches!(method, methods::PUBLISH_HTML | methods::PREVIEW_HTML)
}

/// Wrap the service the device-room relay serves so remote peers can neither
/// receive this device's design requests nor answer or report for them, and
/// can't put a page in one of its chats.
pub fn refuse_over_relay(
    inner: Arc<dyn halterio_rpc::RpcService>,
) -> Arc<dyn halterio_rpc::RpcService> {
    struct LocalOnly(Arc<dyn halterio_rpc::RpcService>);

    #[async_trait::async_trait]
    impl halterio_rpc::RpcService for LocalOnly {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<halterio_rpc::RpcReply, halterio_rpc::RpcError> {
            if is_broker_method(method) || is_page_method(method) {
                return Err(halterio_rpc::RpcError::Failed(
                    "The design broker is only available on the device itself".into(),
                ));
            }
            self.0.handle(method, params).await
        }
    }

    Arc::new(LocalOnly(inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(value: Value) -> Report {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn paths_stay_relative_and_inside() {
        assert_eq!(
            normalize_path("./designs//home.html").unwrap().1,
            "designs/home.html"
        );
        assert_eq!(
            normalize_path("designs\\assets\\logo.svg").unwrap().1,
            "designs/assets/logo.svg"
        );
        for bad in [
            "",
            "  ",
            ".",
            "/etc/passwd",
            "\\server\\share",
            "../secret",
            "designs/../../secret",
            "designs/..",
            "C:\\Windows\\win.ini",
            "C:foo",
            "designs/a\0b",
        ] {
            assert!(normalize_path(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn reads_files_inside_the_checkout_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("designs/assets")).unwrap();
        std::fs::write(root.join("designs/home.html"), "<h1>hi</h1>").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();

        let asset = read_asset(&root, "designs/home.html").unwrap();
        assert_eq!(asset.mime, "text/html");
        assert_eq!(asset.bytes, b"<h1>hi</h1>");

        assert!(matches!(
            read_asset(&root, "../secret.txt"),
            Err(DesignError::Invalid(_))
        ));
        assert!(matches!(
            read_asset(&root, "designs/missing.html"),
            Err(DesignError::NotFound(_))
        ));
        assert!(matches!(
            read_asset(&root, "designs/assets"),
            Err(DesignError::NotFound(_))
        ));
        let absolute = dir.path().join("secret.txt");
        assert!(read_asset(&root, absolute.to_str().unwrap()).is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("designs/out"))
                .unwrap();
            std::os::unix::fs::symlink(dir.path(), root.join("designs/up")).unwrap();
            std::os::unix::fs::symlink(root.join("designs/home.html"), root.join("designs/in"))
                .unwrap();
            assert!(matches!(
                read_asset(&root, "designs/out"),
                Err(DesignError::Invalid(_))
            ));
            assert!(matches!(
                read_asset(&root, "designs/up/secret.txt"),
                Err(DesignError::Invalid(_))
            ));
            // A link that stays inside is fine; the type comes from the target.
            assert_eq!(read_asset(&root, "designs/in").unwrap().mime, "text/html");
        }
    }

    #[test]
    fn exports_land_in_designs_exports_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("designs")).unwrap();
        assert_eq!(
            write_export(&root, "designs/exports/landing.png", b"png").unwrap(),
            "designs/exports/landing.png"
        );
        assert_eq!(
            std::fs::read(root.join("designs/exports/landing.png")).unwrap(),
            b"png"
        );
        // Replaced in place, no temp files left.
        write_export(&root, "./designs/exports/landing.png", b"png2").unwrap();
        assert_eq!(
            std::fs::read(root.join("designs/exports/landing.png")).unwrap(),
            b"png2"
        );
        assert_eq!(
            std::fs::read_dir(root.join("designs/exports"))
                .unwrap()
                .count(),
            1
        );
        write_export(&root, "designs/exports/landing.PDF", b"%PDF").unwrap();
        for bad in [
            "designs/landing.png",
            "designs/exports/sub/landing.png",
            "designs/exports/landing.html",
            "designs/exports/.hidden.png",
            "designs/exports/../landing.png",
            "src/exports/landing.png",
        ] {
            assert!(
                matches!(write_export(&root, bad, b"x"), Err(DesignError::Invalid(_))),
                "{bad} must be refused"
            );
        }
        #[cfg(unix)]
        {
            let other = tempfile::tempdir().unwrap();
            let root = other.path().join("repo");
            std::fs::create_dir_all(root.join("designs")).unwrap();
            std::os::unix::fs::symlink(other.path(), root.join("designs/exports")).unwrap();
            assert!(matches!(
                write_export(&root, "designs/exports/x.png", b"x"),
                Err(DesignError::Invalid(_))
            ));
            assert!(!other.path().join("x.png").exists());
        }
    }

    #[test]
    fn the_canvas_is_written_only_over_what_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let first = "{\"version\": 1, \"frames\": []}\n";
        // Doesn't exist yet: `None` creates it (and designs/).
        let written = write_canvas(&root, first, None).unwrap();
        assert!(written.written);
        assert_eq!(
            written.hash.as_deref(),
            Some(canvas_hash(first.as_bytes()).as_str())
        );
        assert_eq!(
            std::fs::read_to_string(root.join(CANVAS_PATH)).unwrap(),
            first
        );
        // A stale expectation writes nothing and reports the current hash.
        let stale = write_canvas(&root, "{}", None).unwrap();
        assert_eq!(
            stale,
            CanvasWrite {
                written: false,
                hash: written.hash.clone()
            }
        );
        let wrong = write_canvas(&root, "{}", Some("abc")).unwrap();
        assert!(!wrong.written);
        assert_eq!(
            std::fs::read_to_string(root.join(CANVAS_PATH)).unwrap(),
            first
        );
        // The right one replaces it, leaving no temp file.
        let second = write_canvas(&root, "{\"frames\": [1]}", written.hash.as_deref()).unwrap();
        assert!(second.written);
        assert_eq!(
            std::fs::read_to_string(root.join(CANVAS_PATH)).unwrap(),
            "{\"frames\": [1]}"
        );
        assert_eq!(std::fs::read_dir(root.join("designs")).unwrap().count(), 1);
        for bad in ["[]", "not json", "\"text\""] {
            assert!(
                matches!(
                    write_canvas(&root, bad, second.hash.as_deref()),
                    Err(DesignError::Invalid(_))
                ),
                "{bad} must be refused"
            );
        }
        let huge = format!("{{\"x\": \"{}\"}}", "a".repeat(MAX_CANVAS_BYTES));
        assert!(matches!(
            write_canvas(&root, &huge, second.hash.as_deref()),
            Err(DesignError::Invalid(_))
        ));
        #[cfg(unix)]
        {
            // Links out of the checkout are refused, for the folder and the file.
            let other = tempfile::tempdir().unwrap();
            let linked = other.path().join("repo");
            std::fs::create_dir_all(&linked).unwrap();
            std::os::unix::fs::symlink(other.path(), linked.join("designs")).unwrap();
            assert!(matches!(
                write_canvas(&linked, "{}", None),
                Err(DesignError::Invalid(_))
            ));
            let file = other.path().join("elsewhere.json");
            std::fs::write(&file, "{}").unwrap();
            std::fs::remove_file(linked.join("designs")).unwrap();
            std::fs::create_dir(linked.join("designs")).unwrap();
            std::os::unix::fs::symlink(&file, linked.join(CANVAS_PATH)).unwrap();
            assert!(matches!(
                write_canvas(&linked, "{}", Some(&canvas_hash(b"{}"))),
                Err(DesignError::Invalid(_))
            ));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}");
        }
    }

    #[test]
    fn large_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("designs")).unwrap();
        let sized = |name: &str, len: u64| {
            let file = std::fs::File::create(dir.path().join("designs").join(name)).unwrap();
            file.set_len(len).unwrap();
        };
        sized("big.mp4", MAX_ASSET_BYTES + 1);
        assert!(matches!(
            read_asset(dir.path(), "designs/big.mp4"),
            Err(DesignError::TooLarge(_, 25))
        ));
        // Media may be large; everything else stops at 5 MiB.
        sized("video.mp4", MAX_TEXT_ASSET_BYTES + 1);
        assert!(read_asset(dir.path(), "designs/video.mp4").is_ok());
        sized("page.html", MAX_TEXT_ASSET_BYTES + 1);
        let error = read_asset(dir.path(), "designs/page.html").unwrap_err();
        assert_eq!(error, DesignError::TooLarge("designs/page.html".into(), 5));
        assert_eq!(error.to_string(), "designs/page.html is larger than 5 MiB");
        sized("data.bin", MAX_TEXT_ASSET_BYTES + 1);
        assert!(matches!(
            read_asset(dir.path(), "designs/data.bin"),
            Err(DesignError::TooLarge(_, 5))
        ));
    }

    #[test]
    fn only_files_under_designs_are_served() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("designs/.drafts")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("designs/a.html"), "a").unwrap();
        std::fs::write(root.join("designs/.secret.json"), "{}").unwrap();
        std::fs::write(root.join("designs/.drafts/b.html"), "b").unwrap();
        std::fs::write(root.join(".env"), "TOKEN=x").unwrap();
        std::fs::write(root.join(".git/config"), "[core]").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("README.md"), "hi").unwrap();

        assert_eq!(read_asset(&root, "designs/a.html").unwrap().bytes, b"a");
        for bad in [
            ".env",
            ".git/config",
            "src/main.rs",
            "README.md",
            "designs/.secret.json",
            "designs/.drafts/b.html",
            "./designs/../.env",
        ] {
            assert!(
                matches!(read_asset(&root, bad), Err(DesignError::Invalid(_))),
                "{bad} must be refused"
            );
        }
        assert!(is_servable("designs/assets/logo.svg"));
        assert!(!is_servable("designs"));
        assert!(!is_servable("designsx/a.html"));
        assert!(!is_servable("designs/.halterio-save-1.tmp"));
        // `design_open`/`design_screenshot` paths are held to the same rule.
        assert!(resolve_design(&root, "designs/a.html").is_ok());
        assert!(matches!(
            resolve_design(&root, "src/main.rs"),
            Err(DesignError::Invalid(_))
        ));

        #[cfg(unix)]
        {
            // A link under designs/ to a file elsewhere in the checkout is
            // refused like the file itself.
            std::os::unix::fs::symlink(root.join(".env"), root.join("designs/env.txt")).unwrap();
            std::os::unix::fs::symlink(root.join(".git"), root.join("designs/git")).unwrap();
            std::os::unix::fs::symlink(root.join("src/main.rs"), root.join("designs/main.js"))
                .unwrap();
            for bad in ["designs/env.txt", "designs/git/config", "designs/main.js"] {
                assert!(
                    matches!(read_asset(&root, bad), Err(DesignError::Invalid(_))),
                    "{bad} must be refused"
                );
            }
            // So is a designs/ that is a link to another folder.
            let other = dir.path().join("other");
            std::fs::create_dir_all(other.join("designs")).unwrap();
            std::fs::create_dir_all(other.join("src")).unwrap();
            std::fs::write(other.join("src/a.html"), "x").unwrap();
            std::os::unix::fs::symlink(other.join("src"), other.join("designs/src")).unwrap();
            assert!(read_asset(&other, "designs/src/a.html").is_err());
        }
    }

    #[test]
    fn writes_leave_no_temp_files_and_dont_follow_planted_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("designs")).unwrap();
        write_canvas(&root, "{}", None).unwrap();
        write_export(&root, "designs/exports/a.png", b"png").unwrap();
        let names = |folder: &str| -> Vec<String> {
            std::fs::read_dir(root.join(folder))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };
        assert!(names("designs").iter().all(|name| !name.ends_with(".tmp")));
        assert_eq!(names("designs/exports"), vec!["a.png".to_string()]);
        // The temp file is new each time (O_EXCL), never an existing path.
        let target = root.join("designs/x.json");
        replace_atomically(&target, b"1").unwrap();
        replace_atomically(&target, b"2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"2");
    }

    #[test]
    fn mime_types_come_from_the_extension() {
        for (name, mime) in [
            ("a.html", "text/html"),
            ("a.HTM", "text/html"),
            ("a.css", "text/css"),
            ("a.js", "text/javascript"),
            ("a.mjs", "text/javascript"),
            ("a.json", "application/json"),
            ("a.svg", "image/svg+xml"),
            ("a.png", "image/png"),
            ("a.jpg", "image/jpeg"),
            ("a.JPEG", "image/jpeg"),
            ("a.gif", "image/gif"),
            ("a.webp", "image/webp"),
            ("a.avif", "image/avif"),
            ("a.woff", "font/woff"),
            ("a.woff2", "font/woff2"),
            ("a.ttf", "font/ttf"),
            ("a.otf", "font/otf"),
            ("a.ico", "image/x-icon"),
            ("a.mp4", "video/mp4"),
            ("a.webm", "video/webm"),
            ("a.txt", "text/plain"),
            ("a.bin", "application/octet-stream"),
            ("Makefile", "application/octet-stream"),
        ] {
            assert_eq!(mime_for(Path::new(name)), mime, "{name}");
        }
    }

    #[test]
    fn viewports_are_presets_or_widths() {
        let parse = |value: Value| serde_json::from_value::<Viewport>(value);
        assert_eq!(
            parse(json!("Mobile")).unwrap(),
            Viewport::Preset(ViewportPreset::Mobile)
        );
        assert_eq!(parse(json!(390)).unwrap(), Viewport::Width(390));
        assert_eq!(parse(json!("1024px")).unwrap(), Viewport::Width(1024));
        assert!(parse(json!("huge")).is_err());
        assert!(parse(json!(10)).is_err());
        assert!(parse(json!(true)).is_err());
        assert_eq!(
            serde_json::to_value(Viewport::Preset(ViewportPreset::Fit)).unwrap(),
            json!("fit")
        );
        assert_eq!(
            serde_json::to_value(Viewport::Width(834)).unwrap(),
            json!(834)
        );
    }

    #[test]
    fn the_console_keeps_the_latest_entries_until_a_load() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        for n in 0..CONSOLE_CAPACITY + 5 {
            broker
                .report(report(json!({
                    "chatId": "c", "kind": "console", "level": "warn", "message": format!("m{n}"),
                })))
                .unwrap();
        }
        broker
            .report(report(json!({
                "chatId": "c", "kind": "error", "message": "boom", "line": 3, "stack": "at x",
            })))
            .unwrap();
        let console = broker.console("c", false);
        assert_eq!(console.entries.len(), CONSOLE_CAPACITY);
        assert_eq!(console.entries[0].message, "m6");
        let last = console.entries.last().unwrap();
        assert_eq!((last.level.as_str(), last.uncaught), ("error", true));
        assert_eq!(last.line, Some(3));
        assert!(last.at > 0);
        assert!(broker.console("other", false).entries.is_empty());

        // `clear` returns what was there, then empties it.
        assert_eq!(broker.console("c", true).entries.len(), CONSOLE_CAPACITY);
        assert!(broker.console("c", false).entries.is_empty());

        broker
            .report(report(
                json!({ "chatId": "c", "kind": "console", "message": "x" }),
            ))
            .unwrap();
        broker
            .report(report(json!({
                "chatId": "c", "kind": "loaded", "path": "designs/a.html", "title": "A",
            })))
            .unwrap();
        let console = broker.console("c", false);
        assert!(console.entries.is_empty());
        assert_eq!(console.page.unwrap()["title"], "A");

        assert!(
            broker
                .report(report(json!({ "chatId": "c", "kind": "nope" })))
                .is_err()
        );
    }

    #[test]
    fn long_console_messages_are_cut() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        broker
            .report(report(json!({
                "chatId": "c", "kind": "console", "message": "é".repeat(MAX_MESSAGE_CHARS + 10),
            })))
            .unwrap();
        let message = &broker.console("c", false).entries[0].message;
        assert_eq!(message.chars().count(), MAX_MESSAGE_CHARS + 1);
    }

    #[test]
    fn the_latest_selection_is_kept() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        assert!(broker.selection("c").is_none());
        broker
            .report(report(json!({
                "chatId": "c", "kind": "selection", "selection": { "selector": "#a" },
            })))
            .unwrap();
        assert_eq!(broker.selection("c").unwrap()["selector"], "#a");
        broker
            .report(report(json!({
                "chatId": "c", "kind": "selection", "selector": "main > h1", "tag": "h1",
            })))
            .unwrap();
        assert_eq!(broker.selection("c").unwrap()["selector"], "main > h1");
        broker
            .report(report(
                json!({ "chatId": "c", "kind": "selection", "selection": null }),
            ))
            .unwrap();
        assert!(broker.selection("c").is_none());
    }

    #[test]
    fn the_broker_remembers_a_bounded_number_of_chats() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        let loaded = |chat: &str| {
            broker
                .report(report(json!({
                    "chatId": chat, "kind": "loaded", "path": format!("designs/{chat}.html"),
                })))
                .unwrap();
        };
        for n in 0..TRACKED_CHATS {
            loaded(&format!("c{n}"));
        }
        // c0 was used most recently; c1 is now the oldest.
        assert_eq!(broker.last_path("c0").as_deref(), Some("designs/c0.html"));
        loaded("new");
        assert_eq!(broker.chats.lock().unwrap().states.len(), TRACKED_CHATS);
        assert!(broker.last_path("c1").is_none());
        assert!(broker.last_path("c0").is_some());
        assert!(broker.last_path("new").is_some());

        // Only a design (HTML) counts as the last page.
        loaded("asset");
        broker
            .report(report(json!({
                "chatId": "asset", "kind": "loaded", "path": "designs/logo.svg",
            })))
            .unwrap();
        assert!(broker.last_path("asset").is_none());

        broker.forget_chat("new");
        assert!(broker.last_path("new").is_none());
        assert!(broker.console("new", false).page.is_none());
    }

    #[tokio::test]
    async fn requests_fail_fast_without_a_host() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        assert_eq!(
            broker.open("c", "designs/a.html".into(), None),
            Err(DesignError::NoHost)
        );
        assert_eq!(
            broker.screenshot("c", None, None, false).await,
            Err(DesignError::NoHost)
        );
        assert_eq!(
            DesignError::NoHost.to_string(),
            "Open Halterio to render designs"
        );
        // A host that went away no longer counts.
        drop(broker.subscribe());
        assert!(!broker.has_host());
    }

    #[tokio::test]
    async fn screenshots_are_answered_by_the_first_response() {
        let broker = Arc::new(DesignBroker::new(RESPONSE_TIMEOUT));
        let mut first = broker.subscribe();
        let mut second = broker.subscribe();

        broker
            .open("c", "designs/a.html".into(), Some(Viewport::Width(390)))
            .unwrap();
        let open = first.recv().await.unwrap();
        assert_eq!(second.recv().await.unwrap(), open);
        assert_eq!(
            serde_json::to_value(&open).unwrap(),
            json!({
                "requestId": open.request_id, "chatId": "c", "kind": "open",
                "path": "designs/a.html", "viewport": 390,
            })
        );
        broker.open_canvas("c", None, None).unwrap();
        let canvas = first.recv().await.unwrap();
        assert_eq!(second.recv().await.unwrap(), canvas);
        assert_eq!(
            serde_json::to_value(&canvas).unwrap(),
            json!({ "requestId": canvas.request_id, "chatId": "c", "kind": "open", "canvas": true })
        );

        let shot = tokio::spawn({
            let broker = broker.clone();
            async move {
                broker
                    .screenshot(
                        "c",
                        None,
                        Some(Viewport::Preset(ViewportPreset::Mobile)),
                        true,
                    )
                    .await
            }
        });
        let request = first.recv().await.unwrap();
        assert_eq!(second.recv().await.unwrap(), request);
        assert_eq!(request.kind, RequestKind::Screenshot);
        assert_eq!(request.full_page, Some(true));
        assert_ne!(request.request_id, open.request_id);

        // An unrelated answer changes nothing.
        broker.respond(DesignResponse {
            request_id: "design-unknown".into(),
            ok: false,
            ..Default::default()
        });
        broker.respond(DesignResponse {
            request_id: request.request_id.clone(),
            ok: true,
            mime: Some("image/png".into()),
            base64: Some("iVBORw0KGgo=".into()),
            width: Some(390),
            height: Some(844),
            ..Default::default()
        });
        // The second UI's late answer is ignored.
        broker.respond(DesignResponse {
            request_id: request.request_id.clone(),
            ok: false,
            error: Some("late".into()),
            ..Default::default()
        });
        let shot = shot.await.unwrap().unwrap();
        assert_eq!((shot.width, shot.height), (390, 844));
        assert_eq!(shot.base64, "iVBORw0KGgo=");
        assert!(broker.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn host_errors_reach_the_caller() {
        let broker = Arc::new(DesignBroker::new(RESPONSE_TIMEOUT));
        let mut host = broker.subscribe();
        let shot = tokio::spawn({
            let broker = broker.clone();
            async move { broker.screenshot("c", None, None, false).await }
        });
        let request = host.recv().await.unwrap();
        broker.respond(DesignResponse {
            request_id: request.request_id,
            ok: false,
            error: Some("No design is open".into()),
            ..Default::default()
        });
        assert_eq!(
            shot.await.unwrap(),
            Err(DesignError::Host("No design is open".into()))
        );
    }

    /// The wire names are the contract with the UI.
    #[tokio::test]
    async fn page_previews_answer_with_their_height_and_console() {
        let broker = Arc::new(DesignBroker::new(RESPONSE_TIMEOUT));
        assert_eq!(
            broker.preview_html("c", "<p>x</p>".into(), None, None).await,
            Err(DesignError::NoHost)
        );
        let mut host = broker.subscribe();
        let preview = tokio::spawn({
            let broker = broker.clone();
            async move {
                broker
                    .preview_html("c", "<p>x</p>".into(), Some(800), Some("dark".into()))
                    .await
            }
        });
        let request = host.recv().await.unwrap();
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(
            wire,
            json!({
                "requestId": request.request_id, "chatId": "c", "kind": "htmlPreview",
                "html": "<p>x</p>", "width": 800, "appearance": "dark",
            })
        );
        assert_eq!(serde_json::from_value::<DesignRequest>(wire).unwrap(), request);
        // What the UI sends: a fractional height, and more console than a
        // model should read.
        let console: Vec<Value> = (0..CONSOLE_CAPACITY + 5)
            .map(|index| json!({ "level": "log", "message": format!("line {index}") }))
            .collect();
        let response = json!({
            "requestId": request.request_id, "ok": true, "mime": "image/png",
            "base64": "iVBORw0KGgo=", "width": 800, "height": 612, "contentHeight": 611.5,
            "console": console,
        });
        broker.respond(serde_json::from_value(response).unwrap());
        let preview = preview.await.unwrap().unwrap();
        assert_eq!(preview.content_height, 612);
        assert_eq!(preview.console.len(), CONSOLE_CAPACITY);
        assert_eq!(preview.console[0].message, "line 5");
        let wire = serde_json::to_value(&preview).unwrap();
        for key in ["mime", "base64", "width", "height", "contentHeight", "console"] {
            assert!(wire.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn a_page_console_is_cut_like_any_other() {
        let console = bound_page_console(vec![PageConsoleEntry {
            level: "error".into(),
            message: "x".repeat(MAX_MESSAGE_CHARS + 10),
            source: None,
            line: Some(12),
        }]);
        assert_eq!(console[0].message.chars().count(), MAX_MESSAGE_CHARS + 1);
        assert_eq!(console[0].line, Some(12));
    }

    #[tokio::test]
    async fn a_failed_preview_says_why() {
        let broker = Arc::new(DesignBroker::new(RESPONSE_TIMEOUT));
        let mut host = broker.subscribe();
        for (answer, expected) in [
            (
                DesignResponse {
                    ok: false,
                    error: Some("This page didn't finish rendering".into()),
                    ..Default::default()
                },
                "This page didn't finish rendering",
            ),
            (
                DesignResponse {
                    ok: true,
                    base64: Some("iVBORw0KGgo=".into()),
                    width: Some(1),
                    height: Some(1),
                    ..Default::default()
                },
                "The preview answered without an image",
            ),
        ] {
            let preview = tokio::spawn({
                let broker = broker.clone();
                async move { broker.preview_html("c", "x".into(), None, None).await }
            });
            let request = host.recv().await.unwrap();
            broker.respond(DesignResponse {
                request_id: request.request_id,
                ..answer
            });
            assert_eq!(
                preview.await.unwrap(),
                Err(DesignError::Host(expected.into()))
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unanswered_screenshots_time_out() {
        let broker = DesignBroker::new(RESPONSE_TIMEOUT);
        let _host = broker.subscribe();
        let error = broker.screenshot("c", None, None, false).await.unwrap_err();
        assert_eq!(error, DesignError::TimedOut);
        assert_eq!(
            error.to_string(),
            "The Design surface did not answer in time"
        );
        assert!(broker.pending.lock().unwrap().is_empty());
    }
}
