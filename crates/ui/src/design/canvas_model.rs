//! The project canvas (docs/design/design-canvas.md §9): every design of a
//! project laid out side by side on an infinite board, arranged by
//! `designs/canvas.json` in the repo. Pure logic only, so it builds and
//! tests everywhere: the file's schema (a tolerant parser and a stable,
//! diff-friendly writer that keeps fields it doesn't know), the layout
//! (listed frames where the file puts them, everything else auto-placed in
//! rows below), the arrangement edits the board makes, hit-testing and the
//! camera (screen ↔ board, zoom around a point, fit all, snapping).
//!
//! ```json
//! {"version": 1,
//!  "frames": [{"id": "landing-desktop", "path": "designs/landing.html",
//!              "viewport": "desktop", "x": 0, "y": 0, "label": "Landing"}],
//!  "groups": [{"id": "onboarding", "label": "Onboarding",
//!              "x": -40, "y": -60, "width": 3200, "height": 1400}]}
//! ```

use super::model::{self, Viewport};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

/// Where a project's canvas lives in its checkout.
pub const CANVAS_PATH: &str = "designs/canvas.json";
/// The schema version this build writes.
pub const VERSION: u64 = 1;
/// Larger canvas files aren't read (or written).
pub const MAX_CANVAS_BYTES: usize = 1024 * 1024;
/// Frames snap to this grid when dropped (board px).
pub const SNAP: f32 = 8.0;
pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 2.0;
/// Between auto-placed frames in a row, and a new viewport beside its source.
pub const FRAME_GAP: f32 = 120.0;
/// Between rows of auto-placed frames (room for the labels).
pub const ROW_GAP: f32 = 200.0;
/// A row of auto-placed frames wraps after this width.
pub const MAX_ROW_WIDTH: f32 = 6400.0;
/// Coordinates are kept within ± this.
const COORD_LIMIT: f32 = 1.0e6;
/// The zoom levels the toolbar's − and + step through.
pub const ZOOM_STEPS: [f32; 12] = [
    0.1, 0.15, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0,
];

// ---- geometry ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn right(&self) -> f32 {
        self.x + self.width
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
    pub fn translate(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }
    /// Grown by `by` on every side.
    pub fn inflate(&self, by: f32) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            self.width + 2.0 * by,
            self.height + 2.0 * by,
        )
    }
}

/// A frame's size on the board: the viewport's width × the height a design
/// is rendered at off screen for it (Desktop 1440×900, Tablet 834×1194,
/// Mobile 390×844). `Fit` has no width of its own and counts as Desktop.
pub fn frame_size(viewport: Viewport) -> (f32, f32) {
    model::offscreen_size(canvas_viewport(viewport), None)
}

/// The viewports a frame may have: anything but `Fit` (→ Desktop).
pub fn canvas_viewport(viewport: Viewport) -> Viewport {
    match viewport {
        Viewport::Fit => Viewport::Desktop,
        other => other,
    }
}

/// `desktop`, `tablet`, `mobile` or the width (`1280`).
pub fn viewport_name(viewport: Viewport) -> String {
    match canvas_viewport(viewport) {
        Viewport::Desktop => "desktop".into(),
        Viewport::Tablet => "tablet".into(),
        Viewport::Mobile => "mobile".into(),
        other => format!("{}", other.width().unwrap_or(1440.0) as u32),
    }
}

/// `Desktop`, `Tablet`, `Mobile` or `1280 px`, for labels.
pub fn viewport_title(viewport: Viewport) -> String {
    match canvas_viewport(viewport) {
        Viewport::Desktop => "Desktop".into(),
        Viewport::Tablet => "Tablet".into(),
        Viewport::Mobile => "Mobile".into(),
        other => format!("{} px", other.width().unwrap_or(1440.0) as u32),
    }
}

/// Round to the [`SNAP`] grid.
pub fn snap(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    ((value / SNAP).round() * SNAP).clamp(-COORD_LIMIT, COORD_LIMIT)
}

/// The content hash `WriteDesignCanvas` compares against: SHA-256 of the
/// file's bytes, lowercase hex (the engine's `design::canvas_hash`).
pub fn content_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ---- the file -----------------------------------------------------------------------

/// `designs/canvas.json`, parsed. Fields and entries this build doesn't know
/// are kept and written back.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasDoc {
    pub version: u64,
    pub frames: Vec<FrameEntry>,
    pub groups: Vec<GroupEntry>,
    /// Unknown top-level fields.
    pub extra: Map<String, Value>,
    /// Frame entries that couldn't be read (no valid design path, not an
    /// object), written back unchanged after the others.
    pub kept_frames: Vec<Value>,
    pub kept_groups: Vec<Value>,
}

impl Default for CanvasDoc {
    fn default() -> Self {
        Self {
            version: VERSION,
            frames: Vec::new(),
            groups: Vec::new(),
            extra: Map::new(),
            kept_frames: Vec::new(),
            kept_groups: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameEntry {
    pub id: String,
    /// A design file, checkout-relative (`designs/landing.html`).
    pub path: String,
    pub viewport: Viewport,
    /// Board position of the frame's top-left; `None` is auto-placed.
    pub position: Option<(f32, f32)>,
    pub label: Option<String>,
    /// "Removed from the canvas": the design isn't shown (or auto-placed).
    pub hidden: bool,
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupEntry {
    pub id: String,
    pub label: String,
    pub rect: Rect,
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    TooLarge,
    NotJson(String),
    NotObject,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => f.write_str("canvas.json is larger than 1 MiB"),
            Self::NotJson(error) => write!(f, "canvas.json isn’t valid JSON: {error}"),
            Self::NotObject => f.write_str("canvas.json isn’t a JSON object"),
        }
    }
}

fn finite(value: Option<&Value>) -> Option<f32> {
    let number = value?.as_f64()? as f32;
    number
        .is_finite()
        .then(|| number.clamp(-COORD_LIMIT, COORD_LIMIT))
}

fn text(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

/// A frame's design path as written by hand or by an agent: `./` and
/// leading slashes are dropped; it must name an HTML file under `designs/`
/// outside `designs/exports/`.
pub fn normalize_design_path(path: &str) -> Option<String> {
    let mut path = path.trim().replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    let path = path.trim_start_matches('/').to_string();
    (model::is_design_file(&path) && !is_export(&path)).then_some(path)
}

fn is_export(path: &str) -> bool {
    path.starts_with(&format!("{}/", model::EXPORTS_DIR))
}

fn parse_frame(value: &Value) -> Option<FrameEntry> {
    let mut map = value.as_object()?.clone();
    let path = normalize_design_path(map.get("path")?.as_str()?)?;
    map.remove("path");
    let viewport = map
        .remove("viewport")
        .and_then(|value| Viewport::from_wire(&value))
        .map(canvas_viewport)
        .unwrap_or(Viewport::Desktop);
    let x = finite(map.get("x"));
    let y = finite(map.get("y"));
    // Keep a lone coordinate rather than dropping what the author wrote.
    let position = x.zip(y);
    if position.is_some() {
        map.remove("x");
        map.remove("y");
    }
    let label = text(map.remove("label"));
    let hidden = matches!(map.remove("hidden"), Some(Value::Bool(true)));
    let id = text(map.remove("id")).unwrap_or_default();
    Some(FrameEntry {
        id,
        path,
        viewport,
        position,
        label,
        hidden,
        extra: map,
    })
}

fn parse_group(value: &Value) -> Option<GroupEntry> {
    let mut map = value.as_object()?.clone();
    let x = finite(map.get("x"))?;
    let y = finite(map.get("y"))?;
    let width = finite(map.get("width")).filter(|w| *w > 0.0)?;
    let height = finite(map.get("height")).filter(|h| *h > 0.0)?;
    for key in ["x", "y", "width", "height"] {
        map.remove(key);
    }
    let id = text(map.remove("id")).unwrap_or_default();
    let label = text(map.remove("label")).unwrap_or_else(|| id.clone());
    Some(GroupEntry {
        id,
        label,
        rect: Rect::new(x, y, width, height),
        extra: map,
    })
}

/// Read `designs/canvas.json`. Tolerant: a missing `version` is 1, entries
/// without a readable design path are kept aside (and written back), a
/// missing or unknown viewport is Desktop, a frame without both `x` and `y`
/// is auto-placed, and ids are filled in and made unique. Empty text is an
/// empty canvas.
pub fn parse(text: &str) -> Result<CanvasDoc, ParseError> {
    if text.len() > MAX_CANVAS_BYTES {
        return Err(ParseError::TooLarge);
    }
    if text.trim().is_empty() {
        return Ok(CanvasDoc::default());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|error| ParseError::NotJson(error.to_string()))?;
    let Value::Object(mut root) = value else {
        return Err(ParseError::NotObject);
    };
    let version = root
        .remove("version")
        .and_then(|value| value.as_u64())
        .unwrap_or(VERSION)
        .max(1);
    let mut doc = CanvasDoc {
        version,
        ..CanvasDoc::default()
    };
    if let Some(Value::Array(frames)) = root.remove("frames") {
        for value in frames {
            match parse_frame(&value) {
                Some(frame) => doc.frames.push(frame),
                None => doc.kept_frames.push(value),
            }
        }
    }
    if let Some(Value::Array(groups)) = root.remove("groups") {
        for value in groups {
            match parse_group(&value) {
                Some(group) => doc.groups.push(group),
                None => doc.kept_groups.push(value),
            }
        }
    }
    doc.extra = root;
    assign_ids(&mut doc);
    Ok(doc)
}

/// `designs/marketing/Landing.html` at Mobile → `marketing-landing-mobile`.
pub fn frame_id(path: &str, viewport: Viewport) -> String {
    format!(
        "{}-{}",
        slug(&model::design_label(path)),
        viewport_name(viewport)
    )
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "design".into() } else { out }
}

/// Hands out unique ids: `base`, or `base-2`, `base-3`… whichever isn't
/// taken. Each base remembers where its counter got to, so thousands of
/// copies of one id cost linear time, not quadratic.
struct Ids {
    taken: HashSet<String>,
    next: HashMap<String, usize>,
}

impl Ids {
    fn new(taken: HashSet<String>) -> Self {
        Self {
            taken,
            next: HashMap::new(),
        }
    }

    fn claim(&mut self, base: &str) -> String {
        if self.taken.insert(base.to_string()) {
            return base.to_string();
        }
        let next = self.next.entry(base.to_string()).or_insert(2);
        loop {
            let id = format!("{base}-{next}");
            *next += 1;
            if self.taken.insert(id.clone()) {
                return id;
            }
        }
    }
}

fn assign_ids(doc: &mut CanvasDoc) {
    let mut ids = Ids::new(HashSet::new());
    for frame in &mut doc.frames {
        let base = if frame.id.is_empty() {
            frame_id(&frame.path, frame.viewport)
        } else {
            frame.id.clone()
        };
        frame.id = ids.claim(&base);
    }
    let mut ids = Ids::new(HashSet::new());
    for group in &mut doc.groups {
        let base = if group.id.is_empty() {
            slug(&group.label)
        } else {
            group.id.clone()
        };
        group.id = ids.claim(&base);
        if group.label.is_empty() {
            group.label = group.id.clone();
        }
    }
}

fn number(value: f32) -> String {
    if value.fract() == 0.0 && value.abs() < 1.0e9 {
        format!("{}", value as i64)
    } else {
        // Two decimals are plenty for board positions.
        let rounded = (f64::from(value) * 100.0).round() / 100.0;
        serde_json::Number::from_f64(rounded)
            .map(|n| n.to_string())
            .unwrap_or_else(|| "0".into())
    }
}

fn string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}

/// `"key": value` pairs on one line, `{…}`.
fn inline_object(pairs: Vec<(String, String)>, extra: &Map<String, Value>) -> String {
    let mut fields: Vec<String> = pairs
        .into_iter()
        .map(|(key, value)| format!("{}: {value}", string(&key)))
        .collect();
    let mut keys: Vec<&String> = extra.keys().collect();
    keys.sort();
    for key in keys {
        let value = serde_json::to_string(&extra[key]).unwrap_or_else(|_| "null".into());
        fields.push(format!("{}: {value}", string(key)));
    }
    format!("{{{}}}", fields.join(", "))
}

fn frame_json(frame: &FrameEntry) -> String {
    let mut pairs = vec![
        ("id".to_string(), string(&frame.id)),
        ("path".to_string(), string(&frame.path)),
    ];
    if !frame.hidden || frame.viewport != Viewport::Desktop {
        let viewport = serde_json::to_string(&canvas_viewport(frame.viewport).to_wire())
            .unwrap_or_else(|_| "\"desktop\"".into());
        pairs.push(("viewport".into(), viewport));
    }
    if let Some((x, y)) = frame.position {
        pairs.push(("x".into(), number(x)));
        pairs.push(("y".into(), number(y)));
    }
    if let Some(label) = &frame.label {
        pairs.push(("label".into(), string(label)));
    }
    if frame.hidden {
        pairs.push(("hidden".into(), "true".into()));
    }
    inline_object(pairs, &frame.extra)
}

fn group_json(group: &GroupEntry) -> String {
    inline_object(
        vec![
            ("id".into(), string(&group.id)),
            ("label".into(), string(&group.label)),
            ("x".into(), number(group.rect.x)),
            ("y".into(), number(group.rect.y)),
            ("width".into(), number(group.rect.width)),
            ("height".into(), number(group.rect.height)),
        ],
        &group.extra,
    )
}

fn array(name: &str, entries: Vec<String>) -> String {
    if entries.is_empty() {
        return format!("  {}: []", string(name));
    }
    format!(
        "  {}: [\n    {}\n  ]",
        string(name),
        entries.join(",\n    ")
    )
}

/// The canvas as `designs/canvas.json`: pretty-printed with one frame or
/// group per line (so moving a frame changes one line of the diff), known
/// fields in a fixed order, unknown ones after them sorted by name, and
/// unreadable entries kept at the end of their list.
pub fn serialize(doc: &CanvasDoc) -> String {
    let frames = doc
        .frames
        .iter()
        .map(frame_json)
        .chain(
            doc.kept_frames
                .iter()
                .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".into())),
        )
        .collect();
    let groups = doc
        .groups
        .iter()
        .map(group_json)
        .chain(
            doc.kept_groups
                .iter()
                .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".into())),
        )
        .collect();
    let mut parts = vec![
        format!("  \"version\": {}", doc.version),
        array("frames", frames),
        array("groups", groups),
    ];
    let mut keys: Vec<&String> = doc.extra.keys().collect();
    keys.sort();
    for key in keys {
        let value = serde_json::to_string_pretty(&doc.extra[key])
            .unwrap_or_else(|_| "null".into())
            .replace('\n', "\n  ");
        parts.push(format!("  {}: {value}", string(key)));
    }
    format!("{{\n{}\n}}\n", parts.join(",\n"))
}

// ---- layout ---------------------------------------------------------------------------

/// One frame as drawn on the board.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardFrame {
    pub id: String,
    pub path: String,
    pub viewport: Viewport,
    pub rect: Rect,
    pub label: Option<String>,
    /// Has an entry in canvas.json.
    pub listed: bool,
    /// Has a position in canvas.json (otherwise auto-placed).
    pub placed: bool,
    /// The listing is known and doesn't have this file.
    pub missing: bool,
}

impl BoardFrame {
    /// The design's file name, `landing.html`.
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// The board: the listed frames where canvas.json puts them, then every
/// other design (from `designs`, the checkout's listing, when known) and
/// listed frames without a position, auto-placed at their size in rows
/// below everything placed (left-aligned with it), wrapping after
/// [`MAX_ROW_WIDTH`]. Unlisted designs are Desktop frames. Hidden entries
/// and `designs/exports/` don't show.
pub fn layout(doc: &CanvasDoc, designs: Option<&[String]>) -> Vec<BoardFrame> {
    let mut frames = Vec::new();
    let mut auto = Vec::new();
    for frame in &doc.frames {
        if frame.hidden {
            continue;
        }
        let missing = designs.is_some_and(|designs| !designs.contains(&frame.path));
        let (width, height) = frame_size(frame.viewport);
        let entry = BoardFrame {
            id: frame.id.clone(),
            path: frame.path.clone(),
            viewport: canvas_viewport(frame.viewport),
            rect: Rect::new(0.0, 0.0, width, height),
            label: frame.label.clone(),
            listed: true,
            placed: frame.position.is_some(),
            missing,
        };
        match frame.position {
            Some((x, y)) => frames.push(BoardFrame {
                rect: Rect::new(x, y, width, height),
                ..entry
            }),
            None => auto.push(entry),
        }
    }
    let listed: HashSet<&str> = doc.frames.iter().map(|f| f.path.as_str()).collect();
    let mut ids = Ids::new(doc.frames.iter().map(|f| f.id.clone()).collect());
    for design in designs.unwrap_or_default() {
        if listed.contains(design.as_str()) || !model::is_design_file(design) || is_export(design) {
            continue;
        }
        let id = ids.claim(&frame_id(design, Viewport::Desktop));
        let (width, height) = frame_size(Viewport::Desktop);
        auto.push(BoardFrame {
            id,
            path: design.clone(),
            viewport: Viewport::Desktop,
            rect: Rect::new(0.0, 0.0, width, height),
            label: None,
            listed: false,
            placed: false,
            missing: false,
        });
    }
    if auto.is_empty() {
        return frames;
    }
    let placed = frames
        .iter()
        .map(|f| f.rect)
        .chain(doc.groups.iter().map(|g| g.rect))
        .reduce(|a, b| a.union(&b));
    let (left, mut y) = match placed {
        Some(bounds) => (bounds.x, bounds.bottom() + ROW_GAP),
        None => (0.0, 0.0),
    };
    let mut x = left;
    let mut row_height: f32 = 0.0;
    for mut frame in auto {
        let (width, height) = (frame.rect.width, frame.rect.height);
        if x > left && x + width - left > MAX_ROW_WIDTH {
            y += row_height + ROW_GAP;
            x = left;
            row_height = 0.0;
        }
        frame.rect = Rect::new(x, y, width, height);
        x += width + FRAME_GAP;
        row_height = row_height.max(height);
        frames.push(frame);
    }
    frames
}

/// Everything on the board, frames and groups.
pub fn board_bounds(frames: &[BoardFrame], groups: &[GroupEntry]) -> Option<Rect> {
    frames
        .iter()
        .map(|f| f.rect)
        .chain(groups.iter().map(|g| g.rect))
        .reduce(|a, b| a.union(&b))
}

// ---- edits ----------------------------------------------------------------------------

/// Write every auto-placed frame's current position into the file, so an
/// edit never makes the others jump (auto-placement depends on what's
/// placed). Unlisted designs get entries.
pub fn pin_layout(doc: &mut CanvasDoc, frames: &[BoardFrame]) {
    for frame in frames.iter().filter(|f| !f.placed) {
        let position = Some((snap(frame.rect.x), snap(frame.rect.y)));
        match doc.frames.iter_mut().find(|f| f.id == frame.id) {
            Some(entry) => entry.position = position,
            None => doc.frames.push(FrameEntry {
                id: frame.id.clone(),
                path: frame.path.clone(),
                viewport: frame.viewport,
                position,
                label: None,
                hidden: false,
                extra: Map::new(),
            }),
        }
    }
}

/// Move a frame's top-left to `to` (snapped). `frames` is the layout the
/// user saw.
pub fn move_frame(doc: &mut CanvasDoc, frames: &[BoardFrame], id: &str, to: (f32, f32)) -> bool {
    if !frames.iter().any(|f| f.id == id) {
        return false;
    }
    pin_layout(doc, frames);
    match doc.frames.iter_mut().find(|f| f.id == id) {
        Some(entry) => {
            entry.position = Some((snap(to.0), snap(to.1)));
            true
        }
        None => false,
    }
}

/// Add a frame of the same design as `source` at `viewport`, beside it (to
/// its right, moved further right past any frame in the way). Returns the
/// new frame's id.
pub fn add_viewport(
    doc: &mut CanvasDoc,
    frames: &[BoardFrame],
    source: &str,
    viewport: Viewport,
) -> Option<String> {
    let source = frames.iter().find(|f| f.id == source)?.clone();
    let viewport = canvas_viewport(viewport);
    pin_layout(doc, frames);
    let (width, height) = frame_size(viewport);
    let mut rect = Rect::new(
        snap(source.rect.right() + FRAME_GAP),
        source.rect.y,
        width,
        height,
    );
    let others: Vec<Rect> = frames
        .iter()
        .map(|f| f.rect.inflate(FRAME_GAP / 2.0))
        .collect();
    for _ in 0..1000 {
        match others.iter().find(|other| other.intersects(&rect)) {
            Some(other) => rect.x = snap(other.right() + FRAME_GAP / 2.0),
            None => break,
        }
    }
    let id = Ids::new(doc.frames.iter().map(|f| f.id.clone()).collect())
        .claim(&frame_id(&source.path, viewport));
    doc.frames.push(FrameEntry {
        id: id.clone(),
        path: source.path.clone(),
        viewport,
        position: Some((rect.x, rect.y)),
        label: source.label.clone(),
        hidden: false,
        extra: Map::new(),
    });
    Some(id)
}

/// Take a frame off the board; the file stays. When it was the design's
/// last visible frame, a `"hidden": true` entry keeps the design from
/// coming back auto-placed.
pub fn remove_frame(doc: &mut CanvasDoc, frames: &[BoardFrame], id: &str) -> bool {
    let Some(frame) = frames.iter().find(|f| f.id == id).cloned() else {
        return false;
    };
    pin_layout(doc, frames);
    doc.frames.retain(|f| f.id != id);
    let still_shown = doc.frames.iter().any(|f| f.path == frame.path && !f.hidden);
    if !still_shown {
        doc.frames.push(FrameEntry {
            id: frame.id.clone(),
            path: frame.path.clone(),
            viewport: Viewport::Desktop,
            position: None,
            label: None,
            hidden: true,
            extra: Map::new(),
        });
    }
    true
}

/// The designs removed from the canvas.
pub fn hidden_paths(doc: &CanvasDoc) -> Vec<String> {
    let shown: HashSet<&str> = doc
        .frames
        .iter()
        .filter(|f| !f.hidden)
        .map(|f| f.path.as_str())
        .collect();
    let mut hidden: Vec<String> = doc
        .frames
        .iter()
        .filter(|f| f.hidden && !shown.contains(f.path.as_str()))
        .map(|f| f.path.clone())
        .collect();
    hidden.sort();
    hidden.dedup();
    hidden
}

/// Bring removed designs back (auto-placed).
pub fn show_hidden(doc: &mut CanvasDoc) -> bool {
    let before = doc.frames.len();
    doc.frames.retain(|f| !f.hidden);
    doc.frames.len() != before
}

/// Move a group by (`dx`, `dy`) (snapped), with the frames whose centre is
/// inside it.
pub fn move_group(doc: &mut CanvasDoc, frames: &[BoardFrame], id: &str, delta: (f32, f32)) -> bool {
    let Some(group) = doc.groups.iter().find(|g| g.id == id).map(|g| g.rect) else {
        return false;
    };
    let (dx, dy) = (snap(delta.0), snap(delta.1));
    pin_layout(doc, frames);
    let inside: HashSet<&str> = frames
        .iter()
        .filter(|f| group.contains(f.rect.center()))
        .map(|f| f.id.as_str())
        .collect();
    for frame in &mut doc.frames {
        if inside.contains(frame.id.as_str())
            && let Some((x, y)) = frame.position
        {
            frame.position = Some((x + dx, y + dy));
        }
    }
    if let Some(group) = doc.groups.iter_mut().find(|g| g.id == id) {
        group.rect = group.rect.translate(dx, dy);
    }
    true
}

/// The frames that move with a group.
pub fn frames_in_group<'a>(frames: &'a [BoardFrame], group: &Rect) -> Vec<&'a str> {
    frames
        .iter()
        .filter(|f| group.contains(f.rect.center()))
        .map(|f| f.id.as_str())
        .collect()
}

// ---- camera ---------------------------------------------------------------------------

/// Board → screen: `screen = board × zoom + pan`, in points relative to the
/// board's top-left on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub pan: (f32, f32),
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan: (0.0, 0.0),
            zoom: 0.25,
        }
    }
}

pub fn clamp_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

impl Camera {
    pub fn to_screen(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.zoom + self.pan.0, y * self.zoom + self.pan.1)
    }

    pub fn to_board(&self, (x, y): (f32, f32)) -> (f32, f32) {
        ((x - self.pan.0) / self.zoom, (y - self.pan.1) / self.zoom)
    }

    pub fn rect_to_screen(&self, rect: Rect) -> Rect {
        let (x, y) = self.to_screen((rect.x, rect.y));
        Rect::new(x, y, rect.width * self.zoom, rect.height * self.zoom)
    }

    /// The part of the board a `view` (width, height) shows.
    pub fn visible(&self, view: (f32, f32)) -> Rect {
        let (x, y) = self.to_board((0.0, 0.0));
        Rect::new(x, y, view.0 / self.zoom, view.1 / self.zoom)
    }

    /// Zoom to `zoom` (clamped) keeping the board point under `anchor`
    /// (screen) where it is.
    pub fn zoom_at(&mut self, anchor: (f32, f32), zoom: f32) {
        if !anchor.0.is_finite() || !anchor.1.is_finite() {
            return;
        }
        let zoom = clamp_zoom(zoom);
        let ratio = zoom / self.zoom;
        self.pan = (
            anchor.0 - (anchor.0 - self.pan.0) * ratio,
            anchor.1 - (anchor.1 - self.pan.1) * ratio,
        );
        self.zoom = zoom;
    }

    pub fn pan_by(&mut self, (dx, dy): (f32, f32)) {
        if dx.is_finite() && dy.is_finite() {
            self.pan = (self.pan.0 + dx, self.pan.1 + dy);
        }
    }

    /// Show all of `bounds` in `view`, centred with `padding` points around
    /// it, at most at 100%.
    pub fn fit(bounds: Rect, view: (f32, f32), padding: f32) -> Camera {
        let usable = (
            (view.0 - 2.0 * padding).max(40.0),
            (view.1 - 2.0 * padding).max(40.0),
        );
        let zoom = if bounds.width > 0.0 && bounds.height > 0.0 {
            (usable.0 / bounds.width).min(usable.1 / bounds.height)
        } else {
            1.0
        };
        let zoom = zoom.clamp(MIN_ZOOM, 1.0);
        let (cx, cy) = bounds.center();
        Camera {
            pan: (view.0 / 2.0 - cx * zoom, view.1 / 2.0 - cy * zoom),
            zoom,
        }
    }

    /// Centre `rect` at the current zoom.
    pub fn center_on(&mut self, rect: Rect, view: (f32, f32)) {
        let (cx, cy) = rect.center();
        self.pan = (view.0 / 2.0 - cx * self.zoom, view.1 / 2.0 - cy * self.zoom);
    }
}

/// The next of [`ZOOM_STEPS`] above (`direction` > 0) or below `zoom`.
pub fn zoom_step(zoom: f32, direction: i32) -> f32 {
    const EPSILON: f32 = 0.001;
    if direction > 0 {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|step| *step > zoom + EPSILON)
            .unwrap_or(MAX_ZOOM)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|step| *step < zoom - EPSILON)
            .unwrap_or(MIN_ZOOM)
    }
}

/// A ⌘/ctrl-scroll or pinch-free wheel zoom: the factor for a vertical
/// scroll of `delta_y` points (up, positive, zooms in).
pub fn wheel_zoom_factor(delta_y: f32) -> f32 {
    if !delta_y.is_finite() {
        return 1.0;
    }
    (delta_y * 0.0025).clamp(-2.0, 2.0).exp()
}

/// The topmost frame at `point` (screen), including its label strip
/// (`label_height` points above it, at any zoom).
pub fn hit_frame(
    frames: &[BoardFrame],
    camera: &Camera,
    point: (f32, f32),
    label_height: f32,
) -> Option<usize> {
    frames.iter().enumerate().rev().find_map(|(ix, frame)| {
        let mut rect = camera.rect_to_screen(frame.rect);
        rect.y -= label_height;
        rect.height += label_height;
        rect.contains(point).then_some(ix)
    })
}

/// The group whose label chip (above its top-left, `chip` = width, height
/// in points) is at `point` (screen).
pub fn hit_group_label(
    groups: &[GroupEntry],
    camera: &Camera,
    point: (f32, f32),
    chip: impl Fn(&GroupEntry) -> (f32, f32),
) -> Option<usize> {
    groups.iter().enumerate().rev().find_map(|(ix, group)| {
        let rect = camera.rect_to_screen(group.rect);
        let (width, height) = chip(group);
        Rect::new(rect.x, rect.y - height, width, height)
            .contains(point)
            .then_some(ix)
    })
}

/// The grid step (board px, a power of two times 8) whose on-screen spacing
/// is at least `min_spacing` points at `zoom`.
pub fn grid_step(zoom: f32, min_spacing: f32) -> f32 {
    let mut step = SNAP;
    while step * zoom < min_spacing && step < 1.0e5 {
        step *= 2.0;
    }
    step
}

#[cfg(test)]
mod tests {
    use super::*;

    fn designs(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const SAMPLE: &str = r##"{
      "version": 1,
      "frames": [
        {"id": "landing-desktop", "path": "designs/landing.html", "viewport": "desktop", "x": 0, "y": 0, "label": "Landing"},
        {"id": "landing-mobile", "path": "designs/landing.html", "viewport": "mobile", "x": 1600, "y": 0, "note": "agent"},
        {"path": "./designs/onboarding.html", "viewport": "fit"},
        {"path": "src/main.rs", "x": 0, "y": 0},
        {"path": "designs/exports/landing.png"},
        "junk"
      ],
      "groups": [
        {"id": "onboarding", "label": "Onboarding", "x": -40, "y": -60, "width": 3200, "height": 1400, "color": "amber"},
        {"id": "broken", "x": 1}
      ],
      "theme": {"accent": "#fff"}
    }"##;

    #[test]
    fn parses_tolerantly_and_keeps_what_it_does_not_know() {
        let doc = parse(SAMPLE).unwrap();
        assert_eq!(doc.version, 1);
        assert_eq!(doc.frames.len(), 3);
        assert_eq!(doc.frames[0].label.as_deref(), Some("Landing"));
        assert_eq!(doc.frames[1].viewport, Viewport::Mobile);
        assert_eq!(doc.frames[1].extra["note"], "agent");
        // No id: derived; ./ dropped; fit → desktop; no position: auto.
        assert_eq!(doc.frames[2].id, "onboarding-desktop");
        assert_eq!(doc.frames[2].path, "designs/onboarding.html");
        assert_eq!(doc.frames[2].viewport, Viewport::Desktop);
        assert_eq!(doc.frames[2].position, None);
        // Not a design, an export, not an object: kept aside.
        assert_eq!(doc.kept_frames.len(), 3);
        assert_eq!(doc.groups.len(), 1);
        assert_eq!(doc.groups[0].rect, Rect::new(-40.0, -60.0, 3200.0, 1400.0));
        assert_eq!(doc.groups[0].extra["color"], "amber");
        assert_eq!(doc.kept_groups.len(), 1);
        assert_eq!(doc.extra["theme"]["accent"], "#fff");
    }

    #[test]
    fn round_trips_stably_with_one_entry_per_line() {
        let doc = parse(SAMPLE).unwrap();
        let text = serialize(&doc);
        assert_eq!(parse(&text).unwrap(), doc);
        // Writing again changes nothing.
        assert_eq!(serialize(&parse(&text).unwrap()), text);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "{");
        assert_eq!(lines[1], "  \"version\": 1,");
        assert_eq!(lines[2], "  \"frames\": [");
        assert_eq!(
            lines[3],
            r#"    {"id": "landing-desktop", "path": "designs/landing.html", "viewport": "desktop", "x": 0, "y": 0, "label": "Landing"},"#
        );
        assert_eq!(
            lines[4],
            r#"    {"id": "landing-mobile", "path": "designs/landing.html", "viewport": "mobile", "x": 1600, "y": 0, "note": "agent"},"#
        );
        assert!(text.contains(r#"    {"path":"src/main.rs","x":0,"y":0},"#));
        assert!(text.contains(r#"{"id": "onboarding", "label": "Onboarding", "x": -40, "y": -60, "width": 3200, "height": 1400, "color": "amber"}"#));
        assert!(text.contains("  \"theme\": {\n    \"accent\": \"#fff\"\n  }\n}"));
        assert!(text.ends_with("}\n"));
    }

    #[test]
    fn empty_missing_and_broken_files() {
        assert_eq!(parse("").unwrap(), CanvasDoc::default());
        assert_eq!(parse("  \n").unwrap(), CanvasDoc::default());
        assert!(matches!(parse("{"), Err(ParseError::NotJson(_))));
        assert_eq!(parse("[1]"), Err(ParseError::NotObject));
        let huge = format!("{{\"x\": \"{}\"}}", "a".repeat(MAX_CANVAS_BYTES));
        assert_eq!(parse(&huge), Err(ParseError::TooLarge));
        let empty = serialize(&CanvasDoc::default());
        assert_eq!(
            empty,
            "{\n  \"version\": 1,\n  \"frames\": [],\n  \"groups\": []\n}\n"
        );
        // A newer version is read as far as it goes and its number kept.
        let newer =
            parse(r#"{"version": 3, "frames": [{"path": "designs/a.html", "x": 1.5, "y": 2}]}"#)
                .unwrap();
        assert_eq!(newer.version, 3);
        assert_eq!(newer.frames[0].position, Some((1.5, 2.0)));
        assert!(serialize(&newer).contains(r#""x": 1.5, "y": 2"#));
    }

    #[test]
    fn ids_are_filled_in_and_unique() {
        let doc = parse(
            r#"{"frames": [
                {"path": "designs/Marketing/Landing Page.html"},
                {"path": "designs/marketing/landing-page.html"},
                {"id": "x", "path": "designs/a.html", "viewport": 1280},
                {"id": "x", "path": "designs/b.html"}
            ], "groups": [{"label": "Sign up flow", "x": 0, "y": 0, "width": 10, "height": 10}]}"#,
        )
        .unwrap();
        let ids: Vec<&str> = doc.frames.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "marketing-landing-page-desktop",
                "marketing-landing-page-desktop-2",
                "x",
                "x-2"
            ]
        );
        assert_eq!(doc.frames[2].viewport, Viewport::Width(1280));
        assert!(serialize(&doc).contains(r#""viewport": 1280"#));
        assert_eq!(doc.groups[0].id, "sign-up-flow");
        assert_eq!(frame_id("designs/a.html", Viewport::Tablet), "a-tablet");
        assert_eq!(frame_id("designs/a.html", Viewport::Width(1280)), "a-1280");
    }

    #[test]
    fn thousands_of_duplicate_ids_stay_cheap_and_unique() {
        let count = 5000;
        let frames: Vec<String> = (0..count)
            .map(|n| {
                // "x-3" spelled out too, so a counter must skip taken ids.
                let id = if n == 1 { "x-3" } else { "x" };
                format!(r#"{{"id": "{id}", "path": "designs/a.html"}}"#)
            })
            .collect();
        let text = format!(r#"{{"frames": [{}]}}"#, frames.join(","));
        let started = std::time::Instant::now();
        let doc = parse(&text).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
        let ids: HashSet<&str> = doc.frames.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids.len(), count);
        assert_eq!(doc.frames[0].id, "x");
        assert_eq!(doc.frames[1].id, "x-3");
        assert_eq!(doc.frames[2].id, "x-2");
        assert_eq!(doc.frames[3].id, "x-4");
        assert_eq!(doc.frames[count - 1].id, format!("x-{count}"));
    }

    #[test]
    fn frames_are_sized_by_viewport() {
        assert_eq!(frame_size(Viewport::Desktop), (1440.0, 900.0));
        assert_eq!(frame_size(Viewport::Fit), (1440.0, 900.0));
        assert_eq!(frame_size(Viewport::Tablet), (834.0, 1194.0));
        assert_eq!(frame_size(Viewport::Mobile), (390.0, 844.0));
        assert_eq!(viewport_title(Viewport::Width(1280)), "1280 px");
    }

    #[test]
    fn unlisted_designs_are_auto_placed_below_the_listed_ones() {
        let doc = parse(SAMPLE).unwrap();
        let list = designs(&[
            "designs/landing.html",
            "designs/onboarding.html",
            "designs/pricing.html",
            "designs/settings.html",
        ]);
        let frames = layout(&doc, Some(&list));
        let ids: Vec<&str> = frames.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "landing-desktop",
                "landing-mobile",
                "onboarding-desktop",
                "pricing-desktop",
                "settings-desktop"
            ]
        );
        // Placed bounds: the group (-40, -60) … (3160, 1340).
        let row_y = 1340.0 + ROW_GAP;
        assert_eq!(frames[2].rect, Rect::new(-40.0, row_y, 1440.0, 900.0));
        assert_eq!(frames[3].rect.x, -40.0 + 1440.0 + FRAME_GAP);
        assert!(frames[2].listed && !frames[2].placed);
        assert!(!frames[3].listed && !frames[3].placed);
        // Still within the row width.
        assert_eq!(frames[4].rect.x, -40.0 + 2.0 * (1440.0 + FRAME_GAP));
        assert!(frames[4].rect.right() - (-40.0) <= MAX_ROW_WIDTH);
        let many: Vec<String> = (0..6).map(|i| format!("designs/d{i}.html")).collect();
        let frames = layout(&CanvasDoc::default(), Some(&many));
        assert_eq!(frames[0].rect.x, 0.0);
        assert_eq!(frames[0].rect.y, 0.0);
        assert_eq!(frames[4].rect.x, 0.0, "wraps after four desktop frames");
        assert_eq!(frames[4].rect.y, 900.0 + ROW_GAP);
    }

    #[test]
    fn missing_files_hidden_entries_and_exports() {
        let doc = parse(
            r#"{"frames": [
                {"path": "designs/gone.html", "x": 0, "y": 0},
                {"path": "designs/secret.html", "hidden": true}
            ]}"#,
        )
        .unwrap();
        let list = designs(&["designs/secret.html", "designs/exports/x.html"]);
        let frames = layout(&doc, Some(&list));
        assert_eq!(frames.len(), 1);
        assert!(frames[0].missing);
        // Before the listing is known nothing is missing or auto-placed.
        let frames = layout(&doc, None);
        assert_eq!(frames.len(), 1);
        assert!(!frames[0].missing);
        assert_eq!(hidden_paths(&doc), ["designs/secret.html"]);
    }

    #[test]
    fn moving_pins_the_layout_and_snaps() {
        let doc = parse(SAMPLE).unwrap();
        let list = designs(&[
            "designs/landing.html",
            "designs/onboarding.html",
            "designs/pricing.html",
        ]);
        let frames = layout(&doc, Some(&list));
        let mut edited = doc.clone();
        assert!(move_frame(
            &mut edited,
            &frames,
            "pricing-desktop",
            (203.0, -11.0)
        ));
        let pricing = edited
            .frames
            .iter()
            .find(|f| f.id == "pricing-desktop")
            .unwrap();
        assert_eq!(pricing.position, Some((200.0, -8.0)));
        // Auto-placed onboarding got its position, so it doesn't jump.
        let onboarding = edited
            .frames
            .iter()
            .find(|f| f.id == "onboarding-desktop")
            .unwrap();
        assert_eq!(onboarding.position, Some((-40.0, 1544.0)));
        let after = layout(&edited, Some(&list));
        assert_eq!(after[2].rect.y, 1544.0);
        assert!(after.iter().all(|f| f.placed));
        assert!(!move_frame(&mut edited, &after, "nope", (0.0, 0.0)));
        // One line changed for a move once pinned.
        let before_text = serialize(&edited);
        move_frame(&mut edited, &after, "landing-mobile", (1700.0, 0.0));
        let after_text = serialize(&edited);
        let changed = before_text
            .lines()
            .zip(after_text.lines())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(changed, 1);
    }

    #[test]
    fn adding_a_viewport_places_it_beside_the_source() {
        let doc = parse(
            r#"{"frames": [
                {"id": "a", "path": "designs/a.html", "x": 0, "y": 0},
                {"id": "b", "path": "designs/b.html", "x": 1560, "y": 0}
            ]}"#,
        )
        .unwrap();
        let frames = layout(&doc, None);
        let mut edited = doc.clone();
        let id = add_viewport(&mut edited, &frames, "a", Viewport::Mobile).unwrap();
        assert_eq!(id, "a-mobile");
        let added = edited.frames.last().unwrap();
        assert_eq!(added.viewport, Viewport::Mobile);
        assert_eq!(added.path, "designs/a.html");
        // b is in the way at x = 1560: past it.
        let (x, y) = added.position.unwrap();
        assert_eq!(y, 0.0);
        assert!(x >= 1560.0 + 1440.0, "{x}");
        assert_eq!(x % SNAP, 0.0);
        let current = layout(&edited, None);
        let again = add_viewport(&mut edited, &current, "a", Viewport::Mobile);
        assert_eq!(again.as_deref(), Some("a-mobile-2"));
        assert_eq!(
            add_viewport(&mut edited, &frames, "zzz", Viewport::Mobile),
            None
        );
    }

    #[test]
    fn removing_hides_the_last_frame_of_a_design() {
        let doc = parse(
            r#"{"frames": [
                {"id": "a", "path": "designs/a.html", "x": 0, "y": 0},
                {"id": "a-m", "path": "designs/a.html", "viewport": "mobile", "x": 1600, "y": 0}
            ]}"#,
        )
        .unwrap();
        let list = designs(&["designs/a.html", "designs/b.html"]);
        let mut edited = doc.clone();
        assert!(remove_frame(&mut edited, &layout(&doc, Some(&list)), "a-m"));
        assert_eq!(edited.frames.len(), 2, "a stays, b got pinned");
        assert!(edited.frames.iter().all(|f| !f.hidden));
        let current = layout(&edited, Some(&list));
        assert!(remove_frame(&mut edited, &current, "b-desktop"));
        let b: Vec<&FrameEntry> = edited
            .frames
            .iter()
            .filter(|f| f.path == "designs/b.html")
            .collect();
        assert_eq!(b.len(), 1);
        assert!(b[0].hidden && b[0].position.is_none());
        assert!(
            serialize(&edited)
                .contains(r#"{"id": "b-desktop", "path": "designs/b.html", "hidden": true}"#)
        );
        let frames = layout(&edited, Some(&list));
        assert_eq!(frames.len(), 1, "b doesn't come back auto-placed");
        assert_eq!(hidden_paths(&edited), ["designs/b.html"]);
        assert!(show_hidden(&mut edited));
        assert_eq!(layout(&edited, Some(&list)).len(), 2);
        assert!(!show_hidden(&mut edited));
    }

    #[test]
    fn groups_move_with_their_frames() {
        let doc = parse(
            r#"{"frames": [
                {"id": "in", "path": "designs/a.html", "x": 0, "y": 0},
                {"id": "out", "path": "designs/b.html", "x": 5000, "y": 0}
            ], "groups": [{"id": "g", "label": "G", "x": -40, "y": -40, "width": 1600, "height": 1000}]}"#,
        )
        .unwrap();
        let frames = layout(&doc, None);
        assert_eq!(frames_in_group(&frames, &doc.groups[0].rect), ["in"]);
        let mut edited = doc.clone();
        assert!(move_group(&mut edited, &frames, "g", (101.0, 51.0)));
        assert_eq!(edited.groups[0].rect.x, 64.0);
        assert_eq!(edited.groups[0].rect.y, 8.0);
        assert_eq!(edited.frames[0].position, Some((104.0, 48.0)));
        assert_eq!(edited.frames[1].position, Some((5000.0, 0.0)));
        assert!(!move_group(&mut edited, &frames, "nope", (1.0, 1.0)));
    }

    #[test]
    fn camera_transforms_round_trip() {
        let camera = Camera {
            pan: (100.0, 50.0),
            zoom: 0.5,
        };
        assert_eq!(camera.to_screen((200.0, 100.0)), (200.0, 100.0));
        assert_eq!(camera.to_board((200.0, 100.0)), (200.0, 100.0));
        assert_eq!(
            camera.to_board(camera.to_screen((-31.0, 77.0))),
            (-31.0, 77.0)
        );
        assert_eq!(
            camera.rect_to_screen(Rect::new(0.0, 0.0, 1440.0, 900.0)),
            Rect::new(100.0, 50.0, 720.0, 450.0)
        );
        assert_eq!(
            camera.visible((800.0, 600.0)),
            Rect::new(-200.0, -100.0, 1600.0, 1200.0)
        );
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut camera = Camera {
            pan: (10.0, 20.0),
            zoom: 0.5,
        };
        let anchor = (300.0, 200.0);
        let under = camera.to_board(anchor);
        camera.zoom_at(anchor, 1.5);
        assert_eq!(camera.zoom, 1.5);
        let after = camera.to_board(anchor);
        assert!((after.0 - under.0).abs() < 1e-3 && (after.1 - under.1).abs() < 1e-3);
        camera.zoom_at(anchor, 100.0);
        assert_eq!(camera.zoom, MAX_ZOOM);
        camera.zoom_at(anchor, 0.0);
        assert_eq!(camera.zoom, MIN_ZOOM);
        camera.zoom_at(anchor, f32::NAN);
        assert_eq!(camera.zoom, 1.0);
        let before = camera;
        camera.zoom_at((f32::NAN, 0.0), 2.0);
        assert_eq!(camera, before);
        camera.pan_by((5.0, -5.0));
        assert_eq!(camera.pan, (before.pan.0 + 5.0, before.pan.1 - 5.0));
        camera.pan_by((f32::INFINITY, 0.0));
        assert_eq!(camera.pan, (before.pan.0 + 5.0, before.pan.1 - 5.0));
    }

    #[test]
    fn zoom_steps_and_wheel() {
        assert_eq!(zoom_step(1.0, 1), 1.25);
        assert_eq!(zoom_step(1.0, -1), 0.75);
        assert_eq!(zoom_step(0.3, 1), 0.33);
        assert_eq!(zoom_step(0.3, -1), 0.25);
        assert_eq!(zoom_step(2.0, 1), MAX_ZOOM);
        assert_eq!(zoom_step(0.1, -1), MIN_ZOOM);
        assert!(wheel_zoom_factor(40.0) > 1.0);
        assert!(wheel_zoom_factor(-40.0) < 1.0);
        assert_eq!(wheel_zoom_factor(f32::NAN), 1.0);
    }

    #[test]
    fn fit_all_centres_everything_at_most_at_100_percent() {
        let bounds = Rect::new(-40.0, -60.0, 3200.0, 1400.0);
        let camera = Camera::fit(bounds, (800.0, 600.0), 40.0);
        assert!((camera.zoom - 720.0 / 3200.0).abs() < 1e-6);
        let screen = camera.rect_to_screen(bounds);
        assert!((screen.x - 40.0).abs() < 1e-3);
        assert!((screen.center().1 - 300.0).abs() < 1e-3);
        // A small board isn't blown up.
        let small = Camera::fit(Rect::new(0.0, 0.0, 100.0, 100.0), (800.0, 600.0), 40.0);
        assert_eq!(small.zoom, 1.0);
        // A huge one stops at the minimum.
        let huge = Camera::fit(Rect::new(0.0, 0.0, 1.0e6, 10.0), (800.0, 600.0), 40.0);
        assert_eq!(huge.zoom, MIN_ZOOM);
        let mut centred = small;
        centred.center_on(Rect::new(1000.0, 1000.0, 200.0, 100.0), (800.0, 600.0));
        assert_eq!(centred.to_screen((1100.0, 1050.0)), (400.0, 300.0));
    }

    #[test]
    fn hit_testing_finds_the_topmost_frame_and_its_label() {
        let doc = parse(
            r#"{"frames": [
                {"id": "under", "path": "designs/a.html", "x": 0, "y": 0},
                {"id": "over", "path": "designs/b.html", "viewport": "mobile", "x": 100, "y": 100}
            ], "groups": [{"id": "g", "label": "Group", "x": -100, "y": -100, "width": 2000, "height": 1200}]}"#,
        )
        .unwrap();
        let frames = layout(&doc, None);
        let camera = Camera {
            pan: (0.0, 0.0),
            zoom: 0.5,
        };
        assert_eq!(hit_frame(&frames, &camera, (60.0, 60.0), 20.0), Some(1));
        assert_eq!(hit_frame(&frames, &camera, (10.0, 10.0), 20.0), Some(0));
        // The label strip above the frame counts.
        assert_eq!(hit_frame(&frames, &camera, (10.0, -10.0), 20.0), Some(0));
        assert_eq!(hit_frame(&frames, &camera, (10.0, -30.0), 20.0), None);
        assert_eq!(hit_frame(&frames, &camera, (900.0, 10.0), 20.0), None);
        let chip = |_: &GroupEntry| (80.0, 20.0);
        assert_eq!(
            hit_group_label(&doc.groups, &camera, (-40.0, -60.0), chip),
            Some(0)
        );
        assert_eq!(
            hit_group_label(&doc.groups, &camera, (60.0, -60.0), chip),
            None
        );
        assert_eq!(
            hit_group_label(&doc.groups, &camera, (-40.0, -40.0), chip),
            None
        );
    }

    #[test]
    fn content_hashes_are_sha256_hex() {
        assert_eq!(
            content_hash(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn snapping_and_grid() {
        assert_eq!(snap(0.0), 0.0);
        assert_eq!(snap(3.9), 0.0);
        assert_eq!(snap(4.1), 8.0);
        assert_eq!(snap(-12.1), -16.0);
        assert_eq!(snap(f32::NAN), 0.0);
        assert_eq!(snap(1.0e9), COORD_LIMIT);
        assert_eq!(grid_step(1.0, 16.0), 16.0);
        assert_eq!(grid_step(0.1, 16.0), 256.0);
        assert_eq!(grid_step(2.0, 16.0), 8.0);
    }

    #[test]
    fn rect_helpers() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert!(a.intersects(&b));
        assert!(!a.intersects(&Rect::new(10.0, 0.0, 5.0, 5.0)));
        assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 15.0));
        assert_eq!(a.inflate(2.0), Rect::new(-2.0, -2.0, 14.0, 14.0));
        assert!(a.contains((10.0, 10.0)));
        assert_eq!(
            board_bounds(&layout(&parse(SAMPLE).unwrap(), None), &[]),
            Some(Rect::new(-40.0, 0.0, 2030.0, 1340.0 + ROW_GAP + 900.0))
        );
        assert_eq!(
            normalize_design_path("/designs/a.html").as_deref(),
            Some("designs/a.html")
        );
        assert_eq!(
            normalize_design_path("designs\\a.html").as_deref(),
            Some("designs/a.html")
        );
        assert_eq!(normalize_design_path("designs/exports/a.html"), None);
        assert_eq!(normalize_design_path("designs/a.css"), None);
    }
}
