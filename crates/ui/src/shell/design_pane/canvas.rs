//! The project canvas in the Design surface (docs/design/design-canvas.md
//! §9): the Canvas half of the toolbar's Page | Canvas toggle. Every design
//! of a project on one infinite board, arranged by `designs/canvas.json` in
//! the repo (the pure model is `crate::design::canvas_model`).
//!
//! - **Per project.** The board's state ([`ProjectCanvas`]: the file, the
//!   camera, the selection, the thumbnails) is keyed by the checkout (its
//!   device and root), not the chat, so two chats of one project show the same
//!   canvas. A worktree chat has its own checkout, so its branch's copy.
//! - **Thumbnails, not web views.** Each frame is a PNG of the design at its
//!   viewport, rendered one at a time by a hidden [`DesignView`] per project
//!   (the off-screen snapshot path agents' screenshots use) and drawn with
//!   GPUI `img`. Cached by (path, viewport) with a generation that the
//!   checkout watcher bumps when the design (or a shared asset) changes;
//!   only frames in view are rendered.
//! - **Writes** go through `WriteDesignCanvas` with the content hash last
//!   read; a conflict (an agent edited the file) re-reads and re-applies the
//!   edit. The file is only written when the user changes the arrangement.

use super::edit::CanvasWriteResult;
use super::*;
use crate::design::canvas_model::{self as cm, BoardFrame, Camera, CanvasDoc};
use gpui::{MouseButton, Point};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// The label strip above each frame, in points (at any zoom).
const LABEL_HEIGHT: f32 = 22.0;
/// A group's label chip, above its top-left.
const GROUP_CHIP_HEIGHT: f32 = 26.0;
/// A group is drawn this much taller (points, at any zoom) so the labels of
/// the frames at its top stay inside it.
const GROUP_LABEL_ROOM: f32 = LABEL_HEIGHT + 8.0;
/// Around everything when fitting.
const FIT_PADDING: f32 = 56.0;
/// A press moves this far before it's a drag.
const DRAG_THRESHOLD: f32 = 3.0;
/// Frames this close to the view (points) still render.
const CULL_MARGIN: f32 = 240.0;
/// Thumbnails: about 1× CSS px for Desktop, 2× for Mobile.
const THUMB_LIMITS: design::SnapshotLimits = design::SnapshotLimits {
    max_width: 1440.0,
    max_height: 2400.0,
};
const RENDER_LOAD_TIMEOUT: Duration = Duration::from_secs(15);
/// The hidden view that renders thumbnails is let go this long after its
/// last render (its page's scripts stop with it); the next render makes a
/// new one.
const RENDERER_IDLE: Duration = Duration::from_secs(10);
const RENDER_TIMEOUT: Duration = Duration::from_secs(20);
/// After `loaded`, for fonts and first paint.
const RENDER_SETTLE: Duration = Duration::from_millis(300);
/// Changes from both chats' watchers of one checkout are merged.
const CHANGE_DEBOUNCE: Duration = Duration::from_millis(200);
/// Fewer grid dots than this are drawn, else none.
const MAX_GRID_DOTS: f32 = 6000.0;

type ThumbKey = (String, String);
/// An arrangement edit, applied to the file's latest content.
type CanvasOp = Rc<dyn Fn(&mut CanvasDoc, &[BoardFrame]) -> bool>;

fn thumb_key(path: &str, viewport: Viewport) -> ThumbKey {
    (path.to_string(), cm::viewport_name(viewport))
}

struct Thumb {
    generation: u64,
    result: Result<Arc<gpui::Image>, String>,
}

enum Drag {
    Pan {
        start: Point<Pixels>,
        pan: (f32, f32),
    },
    Frame {
        id: String,
        start: Point<Pixels>,
        origin: (f32, f32),
        offset: (f32, f32),
        moved: bool,
    },
    Group {
        id: String,
        start: Point<Pixels>,
        origin: (f32, f32),
        members: Vec<String>,
        offset: (f32, f32),
        moved: bool,
    },
}

/// One project's board.
pub(super) struct ProjectCanvas {
    /// A chat of the project: its id addresses the checkout.
    pub(super) chat: String,
    /// The checkout folder's name, for the toolbar.
    name: String,
    /// canvas.json as last read or written; its content hash (`None`: no file).
    disk: CanvasDoc,
    hash: Option<String>,
    /// What the board shows: `disk` with edits not yet written.
    doc: CanvasDoc,
    read: bool,
    /// canvas.json couldn't be read; the board keeps the last good one and
    /// edits are refused until it's fixed.
    error: Option<String>,
    designs: Option<Vec<String>>,
    frames: Vec<BoardFrame>,
    camera: Option<Camera>,
    selection: Option<String>,
    drag: Option<Drag>,
    /// The board on screen, from the last paint (window coordinates).
    bounds: Rc<Cell<Option<gpui::Bounds<Pixels>>>>,
    thumbs: HashMap<ThumbKey, Thumb>,
    generation: u64,
    path_generations: HashMap<String, u64>,
    renderer: Option<Entity<DesignView>>,
    rendering: Option<ThumbKey>,
    render_task: Option<Task<()>>,
    /// Lets the renderer go after [`RENDERER_IDLE`].
    idle_task: Option<Task<()>>,
    read_task: Option<Task<()>>,
    reread: bool,
    ops: VecDeque<CanvasOp>,
    writing: bool,
    change_task: Option<Task<()>>,
    pending_paths: Vec<String>,
    pending_all: bool,
    pending_read: bool,
}

impl ProjectCanvas {
    fn new(chat: String, name: String) -> Self {
        Self {
            chat,
            name,
            disk: CanvasDoc::default(),
            hash: None,
            doc: CanvasDoc::default(),
            read: false,
            error: None,
            designs: None,
            frames: Vec::new(),
            camera: None,
            selection: None,
            drag: None,
            bounds: Rc::new(Cell::new(None)),
            thumbs: HashMap::new(),
            generation: 0,
            path_generations: HashMap::new(),
            renderer: None,
            rendering: None,
            render_task: None,
            idle_task: None,
            read_task: None,
            reread: false,
            ops: VecDeque::new(),
            writing: false,
            change_task: None,
            pending_paths: Vec::new(),
            pending_all: false,
            pending_read: false,
        }
    }

    fn relayout(&mut self) {
        self.frames = cm::layout(&self.doc, self.designs.as_deref());
        if let Some(selected) = &self.selection
            && !self.frames.iter().any(|frame| &frame.id == selected)
        {
            self.selection = None;
        }
    }

    fn generation_of(&self, path: &str) -> u64 {
        self.generation + self.path_generations.get(path).copied().unwrap_or(0)
    }

    fn frame(&self, id: &str) -> Option<&BoardFrame> {
        self.frames.iter().find(|frame| frame.id == id)
    }

    /// The board's size on screen.
    fn view_size(&self) -> Option<(f32, f32)> {
        let bounds = self.bounds.get()?;
        let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        (size.0 > 1.0 && size.1 > 1.0).then_some(size)
    }

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let origin = self
            .bounds
            .get()
            .map(|bounds| bounds.origin)
            .unwrap_or_default();
        (
            f32::from(position.x - origin.x),
            f32::from(position.y - origin.y),
        )
    }

    fn fit_camera(&self) -> Option<Camera> {
        let view = self.view_size()?;
        Some(match cm::board_bounds(&self.frames, &self.doc.groups) {
            Some(bounds) => Camera::fit(bounds, view, FIT_PADDING),
            None => Camera {
                pan: (view.0 / 2.0, view.1 / 2.0),
                zoom: 0.25,
            },
        })
    }

    /// Take the thumbnails out of GPUI's image cache (the canvas is going).
    pub(super) fn evict_thumbnails(self, cx: &mut App) {
        for thumb in self.thumbs.into_values() {
            if let Ok(image) = thumb.result {
                gpui::ImageSource::Image(image).evict(None, cx);
            }
        }
    }

    /// The thumbnails being rendered or waiting to be.
    fn pending_renders(&self) -> usize {
        self.frames
            .iter()
            .filter(|frame| !frame.missing)
            .filter(|frame| {
                self.thumbs
                    .get(&thumb_key(&frame.path, frame.viewport))
                    .is_none_or(|thumb| thumb.generation != self.generation_of(&frame.path))
            })
            .count()
    }
}

/// The right-click / "⋯" menu: a frame's, or the board's.
#[derive(Clone)]
pub(super) struct CanvasMenu {
    project: String,
    chat: String,
    frame: Option<String>,
    position: Point<Pixels>,
}

/// The selector a frame-level design comment cites.
pub(super) fn frame_selector(viewport: Viewport) -> String {
    let viewport = cm::canvas_viewport(viewport);
    format!(
        "body (whole page, {} {} px)",
        cm::viewport_name(viewport)
            .parse::<u32>()
            .map(|_| "width".to_string())
            .unwrap_or_else(|_| cm::viewport_name(viewport)),
        viewport.width().unwrap_or(1440.0) as u32
    )
}

impl Shell {
    // ---- projects -----------------------------------------------------------------

    /// The project (checkout) a chat's canvas belongs to: its device and
    /// root, so chats sharing a checkout share the canvas.
    pub(super) fn design_project_key(&self, chat_id: &str, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let context = crate::files::client::FilesRequestContext::for_chat(state, chat_id)?;
        let device = context
            .target_device_id
            .clone()
            .unwrap_or_else(|| "local".into());
        Some(format!("{device}\u{1f}{}", context.cwd))
    }

    /// The chat's project canvas, created (and read) on first use.
    pub(super) fn ensure_project_canvas(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let key = self.design_project_key(chat_id, cx)?;
        let designs = self
            .design
            .chats
            .get(chat_id)
            .and_then(|chat| chat.designs.ready().cloned());
        if let Some(chat) = self.design.chats.get_mut(chat_id) {
            chat.project = Some(key.clone());
        }
        let chat_exists = |chat: &str, shell: &Shell, cx: &App| {
            shell.state.read(cx).chats.iter().any(|row| row.id == chat)
        };
        match self.design.projects.get(&key) {
            Some(canvas) => {
                // The chat that created it may be gone.
                if !chat_exists(&canvas.chat.clone(), self, cx)
                    && let Some(canvas) = self.design.projects.get_mut(&key)
                {
                    canvas.chat = chat_id.to_string();
                    canvas.renderer = None;
                }
                if let Some(canvas) = self.design.projects.get_mut(&key)
                    && canvas.designs.is_none()
                    && designs.is_some()
                {
                    canvas.designs = designs;
                    canvas.relayout();
                }
            }
            None => {
                let name = key
                    .rsplit(['/', '\\'])
                    .find(|segment| !segment.is_empty())
                    .unwrap_or("Project")
                    .to_string();
                let mut canvas = ProjectCanvas::new(chat_id.to_string(), name);
                canvas.designs = designs;
                canvas.relayout();
                self.design.projects.insert(key.clone(), canvas);
                self.read_canvas(&key, cx);
            }
        }
        Some(key)
    }

    /// The listing of a project's designs changed (any of its chats).
    pub(super) fn canvas_designs_listed(
        &mut self,
        chat_id: &str,
        designs: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self
            .design
            .chats
            .get(chat_id)
            .and_then(|chat| chat.project.clone())
        else {
            return;
        };
        if let Some(canvas) = self.design.projects.get_mut(&key)
            && canvas.designs.as_deref() != Some(designs)
        {
            canvas.designs = Some(designs.to_vec());
            canvas.relayout();
            // Pictures of designs that are gone.
            let stale: Vec<ThumbKey> = canvas
                .thumbs
                .keys()
                .filter(|(path, _)| !designs.contains(path))
                .cloned()
                .collect();
            for key in stale {
                if let Some(Thumb {
                    result: Ok(image), ..
                }) = canvas.thumbs.remove(&key)
                {
                    cx.defer(move |cx| gpui::ImageSource::Image(image).evict(None, cx));
                }
            }
            cx.notify();
        }
    }

    /// Files changed in a chat's checkout: thumbnails to redo, the canvas
    /// file to read again. Merged over [`CHANGE_DEBOUNCE`].
    pub(super) fn canvas_files_changed(
        &mut self,
        chat_id: &str,
        changed: &[String],
        resync: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self
            .design
            .chats
            .get(chat_id)
            .and_then(|chat| chat.project.clone())
        else {
            return;
        };
        let Some(canvas) = self.design.projects.get_mut(&key) else {
            return;
        };
        let mut any = resync;
        if resync {
            canvas.pending_all = true;
            canvas.pending_read = true;
        }
        for path in changed {
            if path == cm::CANVAS_PATH {
                canvas.pending_read = true;
                any = true;
            } else if path.starts_with(&format!("{}/", model::EXPORTS_DIR))
                || path == model::EXPORTS_DIR
            {
            } else if model::is_design_file(path) {
                canvas.pending_paths.push(path.clone());
                any = true;
            } else if path.starts_with("designs/") || path == model::DESIGNS_DIR {
                // Shared CSS, assets, folders: every design may look different.
                canvas.pending_all = true;
                any = true;
            }
        }
        if !any || canvas.change_task.is_some() {
            return;
        }
        canvas.change_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHANGE_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.apply_canvas_changes(&key, cx));
        }));
    }

    fn apply_canvas_changes(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        canvas.change_task = None;
        if std::mem::take(&mut canvas.pending_all) {
            canvas.generation += 1;
        }
        for path in std::mem::take(&mut canvas.pending_paths) {
            *canvas.path_generations.entry(path).or_default() += 1;
        }
        let read = std::mem::take(&mut canvas.pending_read);
        if read {
            self.read_canvas(key, cx);
        }
        cx.notify();
    }

    // ---- the file --------------------------------------------------------------

    fn read_canvas(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        if canvas.writing || !canvas.ops.is_empty() {
            canvas.reread = true;
            return;
        }
        let chat = canvas.chat.clone();
        let Some(files) = self.design_files(&chat, cx) else {
            if let Some(canvas) = self.design.projects.get_mut(key) {
                canvas.read = true;
                canvas.error = Some("Halterio isn’t connected to this project’s device.".into());
            }
            return;
        };
        let project = key.to_string();
        let task = cx.spawn(async move |this, cx| {
            let result = files.read_canvas(&chat).await;
            let _ = this.update(cx, |this, cx| this.canvas_read(&project, result, cx));
        });
        if let Some(canvas) = self.design.projects.get_mut(key) {
            canvas.read_task = Some(task);
        }
    }

    fn canvas_read(
        &mut self,
        key: &str,
        result: Result<Option<super::edit::CanvasFile>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        canvas.read_task = None;
        if canvas.writing || !canvas.ops.is_empty() {
            canvas.reread = true;
            return;
        }
        match result {
            Ok(None) => {
                canvas.disk = CanvasDoc::default();
                canvas.doc = CanvasDoc::default();
                canvas.hash = None;
                canvas.error = None;
            }
            Ok(Some(file)) => {
                if canvas.read && canvas.hash.as_deref() == Some(file.hash.as_str()) {
                    return;
                }
                canvas.hash = Some(file.hash);
                match cm::parse(&file.text) {
                    Ok(doc) => {
                        canvas.disk = doc.clone();
                        canvas.doc = doc;
                        canvas.error = None;
                    }
                    Err(error) => {
                        canvas.error = Some(crate::user_error::describe(
                            &format!("read {}", cm::CANVAS_PATH),
                            &error,
                        ))
                    }
                }
            }
            Err(error) => {
                canvas.error = Some(crate::user_error::describe(
                    &format!("read {}", cm::CANVAS_PATH),
                    &error,
                ));
            }
        }
        canvas.read = true;
        canvas.relayout();
        cx.notify();
    }

    /// Change the arrangement: shown at once, then written to canvas.json
    /// (in order, each against the file's latest content).
    fn edit_canvas(
        &mut self,
        key: &str,
        op: impl Fn(&mut CanvasDoc, &[BoardFrame]) -> bool + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return false;
        };
        if let Some(error) = &canvas.error {
            let message = if error.starts_with("Couldn’t") {
                format!("Couldn’t change the layout. {error}")
            } else {
                format!("Couldn’t change the layout. Fix {} first: {error}", cm::CANVAS_PATH)
            };
            crate::toast::error(cx, message);
            return false;
        }
        if canvas.doc.version > cm::VERSION {
            crate::toast::error(
                cx,
                format!(
                    "{} was written by a newer Halterio; it can’t be changed here.",
                    cm::CANVAS_PATH
                ),
            );
            return false;
        }
        let mut doc = canvas.doc.clone();
        if !op(&mut doc, &canvas.frames) {
            return false;
        }
        canvas.doc = doc;
        canvas.relayout();
        canvas.ops.push_back(Rc::new(op));
        self.pump_canvas_writes(key, cx);
        cx.notify();
        true
    }

    fn pump_canvas_writes(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(chat) = self
            .design
            .projects
            .get(key)
            .filter(|canvas| !canvas.writing && !canvas.ops.is_empty())
            .map(|canvas| canvas.chat.clone())
        else {
            return;
        };
        let files = self.design_files(&chat, cx);
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(op) = canvas.ops.pop_front() else {
            return;
        };
        let base = canvas.disk.clone();
        let hash = canvas.hash.clone();
        let designs = canvas.designs.clone();
        let Some(files) = files else {
            if let Some(canvas) = self.design.projects.get_mut(key) {
                canvas.ops.clear();
                canvas.doc = canvas.disk.clone();
                canvas.relayout();
            }
            crate::toast::error(cx, "Halterio isn’t connected to this project’s device.");
            return;
        };
        canvas.writing = true;
        let project = key.to_string();
        cx.spawn(async move |this, cx| {
            enum Outcome {
                Written(CanvasDoc, Option<String>),
                Unchanged(CanvasDoc, Option<String>),
                Failed(String),
            }
            let mut base = base;
            let mut hash = hash;
            let mut outcome =
                Outcome::Failed(format!("{} kept changing; try again.", cm::CANVAS_PATH));
            for _ in 0..3 {
                let mut doc = base.clone();
                let frames = cm::layout(&doc, designs.as_deref());
                if !op(&mut doc, &frames) {
                    outcome = Outcome::Unchanged(base.clone(), hash.clone());
                    break;
                }
                let text = cm::serialize(&doc);
                match files.write_canvas(&chat, &text, hash.as_deref()).await {
                    Ok(CanvasWriteResult::Written { hash }) => {
                        outcome = Outcome::Written(doc, hash);
                        break;
                    }
                    Ok(CanvasWriteResult::Conflict) => match files.read_canvas(&chat).await {
                        Ok(None) => {
                            base = CanvasDoc::default();
                            hash = None;
                        }
                        Ok(Some(file)) => match cm::parse(&file.text) {
                            Ok(doc) => {
                                base = doc;
                                hash = Some(file.hash);
                            }
                            Err(error) => {
                                outcome = Outcome::Failed(error.to_string());
                                break;
                            }
                        },
                        Err(error) => {
                            outcome = Outcome::Failed(error);
                            break;
                        }
                    },
                    Err(error) => {
                        outcome = Outcome::Failed(error);
                        break;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                let Some(canvas) = this.design.projects.get_mut(&project) else {
                    return;
                };
                canvas.writing = false;
                match outcome {
                    Outcome::Written(doc, hash) | Outcome::Unchanged(doc, hash) => {
                        canvas.disk = doc;
                        canvas.hash = hash;
                    }
                    Outcome::Failed(error) => {
                        canvas.ops.clear();
                        canvas.reread = true;
                        let message = crate::user_error::describe("save the canvas", &error);
                        crate::toast::error(cx, message);
                    }
                }
                if canvas.ops.is_empty() {
                    canvas.doc = canvas.disk.clone();
                    canvas.relayout();
                    if std::mem::take(&mut canvas.reread) {
                        this.read_canvas(&project, cx);
                    }
                } else {
                    this.pump_canvas_writes(&project, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- thumbnails --------------------------------------------------------------

    /// Render the next frame in view whose thumbnail is missing or stale,
    /// one at a time, nearest the middle of the view first.
    fn pump_canvas_renders(&mut self, key: &str, cx: &mut Context<Self>) {
        let window = self.design.host.window;
        let Some(canvas) = self.design.projects.get(key) else {
            return;
        };
        if canvas.rendering.is_some() || window.is_none() {
            return;
        }
        let (Some(camera), Some(view)) = (canvas.camera, canvas.view_size()) else {
            return;
        };
        let visible = camera
            .visible(view)
            .inflate(CULL_MARGIN / camera.zoom.max(0.01));
        let (vx, vy) = visible.center();
        let next = canvas
            .frames
            .iter()
            .filter(|frame| !frame.missing && frame.rect.intersects(&visible))
            .filter(|frame| {
                canvas
                    .thumbs
                    .get(&thumb_key(&frame.path, frame.viewport))
                    .is_none_or(|thumb| thumb.generation != canvas.generation_of(&frame.path))
            })
            .min_by(|a, b| {
                let distance = |frame: &BoardFrame| {
                    let (x, y) = frame.rect.center();
                    (x - vx).hypot(y - vy)
                };
                distance(a).total_cmp(&distance(b))
            })
            .map(|frame| (frame.path.clone(), frame.viewport));
        if let Some((path, viewport)) = next {
            self.render_thumbnail(key, path, viewport, cx);
        }
    }

    fn render_thumbnail(
        &mut self,
        key: &str,
        path: String,
        viewport: Viewport,
        cx: &mut Context<Self>,
    ) {
        let window = self.design.host.window;
        let Some(chat) = self.design.projects.get(key).map(|c| c.chat.clone()) else {
            return;
        };
        let source = self.design_source(&chat, cx);
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let renderer = canvas
            .renderer
            .get_or_insert_with(|| cx.new(|cx| DesignView::new(chat.clone(), source, cx)))
            .clone();
        let generation = canvas.generation_of(&path);
        let thumb = thumb_key(&path, viewport);
        canvas.rendering = Some(thumb.clone());
        canvas.idle_task = None;
        renderer.update(cx, |view, cx| view.open(&path, Some(viewport), cx));
        let project = key.to_string();
        let task = cx.spawn(async move |this, cx| {
            let timeout = cx.background_executor().timer(RENDER_TIMEOUT);
            let capture = async {
                let window = window.ok_or("The Halterio window isn’t ready yet.")?;
                cx.update_window(window, |_, window, cx| {
                    renderer.update(cx, |view, cx| {
                        view.attach(window, cx);
                        view.stage_offscreen(viewport);
                    })
                })
                .map_err(|_| "The Halterio window closed.".to_string())?;
                renderer
                    .update(cx, |view, cx| view.when_loaded(RENDER_LOAD_TIMEOUT, cx))
                    .await?;
                cx.background_executor().timer(RENDER_SETTLE).await;
                renderer.update(cx, |view, _| view.stage_offscreen(viewport));
                renderer
                    .update(cx, |view, cx| view.snapshot_within(false, THUMB_LIMITS, cx))
                    .await
            };
            let result = {
                use futures::FutureExt as _;
                futures::select! {
                    result = capture.fuse() => result,
                    _ = timeout.fuse() => Err("Rendering took too long.".to_string()),
                }
            };
            let result = result
                .map(|shot| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, shot.png)));
            let _ = this.update(cx, |this, cx| {
                this.thumbnail_rendered(&project, thumb, generation, result, cx)
            });
        });
        if let Some(canvas) = self.design.projects.get_mut(key) {
            canvas.render_task = Some(task);
        }
    }

    fn thumbnail_rendered(
        &mut self,
        key: &str,
        thumb: ThumbKey,
        generation: u64,
        result: Result<Arc<gpui::Image>, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        canvas.rendering = None;
        canvas.render_task = None;
        // Unless another render starts first, the renderer (and its page's
        // scripts) goes after a while.
        let project = key.to_string();
        canvas.idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RENDERER_IDLE).await;
            let _ = this.update(cx, |this, _| {
                if let Some(canvas) = this.design.projects.get_mut(&project)
                    && canvas.rendering.is_none()
                {
                    canvas.renderer = None;
                    canvas.idle_task = None;
                }
            });
        }));
        if let Err(error) = &result {
            tracing::debug!(path = %thumb.0, %error, "design thumbnail failed");
        }
        // A failed re-render keeps the last good picture.
        let keep_old = result.is_err()
            && canvas
                .thumbs
                .get(&thumb)
                .is_some_and(|old| old.result.is_ok());
        if keep_old {
            if let Some(old) = canvas.thumbs.get_mut(&thumb) {
                old.generation = generation;
            }
        } else if let Some(Thumb {
            result: Ok(old), ..
        }) = canvas.thumbs.insert(thumb, Thumb { generation, result })
        {
            cx.defer(move |cx| gpui::ImageSource::Image(old).evict(None, cx));
        }
        cx.notify();
    }

    // ---- camera -------------------------------------------------------------------

    fn canvas_zoom_by_step(&mut self, key: &str, direction: i32, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let (Some(mut camera), Some(view)) = (canvas.camera, canvas.view_size()) else {
            return;
        };
        let zoom = if direction == 0 {
            1.0
        } else {
            cm::zoom_step(camera.zoom, direction)
        };
        camera.zoom_at((view.0 / 2.0, view.1 / 2.0), zoom);
        canvas.camera = Some(camera);
        cx.notify();
    }

    fn canvas_fit_all(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(canvas) = self.design.projects.get_mut(key)
            && let Some(camera) = canvas.fit_camera()
        {
            canvas.camera = Some(camera);
            cx.notify();
        }
    }

    fn canvas_wheel(&mut self, key: &str, event: &gpui::ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(mut camera) = canvas.camera else {
            return;
        };
        let delta = match event.delta {
            gpui::ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            gpui::ScrollDelta::Lines(p) => (p.x * 40.0, p.y * 40.0),
        };
        if event.modifiers.platform || event.modifiers.control {
            let anchor = canvas.local(event.position);
            camera.zoom_at(anchor, camera.zoom * cm::wheel_zoom_factor(delta.1));
        } else {
            camera.pan_by(delta);
        }
        canvas.camera = Some(camera);
        cx.notify();
    }

    fn canvas_pinch(&mut self, key: &str, event: &gpui::PinchEvent, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(mut camera) = canvas.camera else {
            return;
        };
        if event.phase == gpui::TouchPhase::Ended || !event.delta.is_finite() {
            return;
        }
        let anchor = canvas.local(event.position);
        camera.zoom_at(anchor, camera.zoom * (1.0 + event.delta).max(0.01));
        canvas.camera = Some(camera);
        cx.notify();
    }

    // ---- pointer --------------------------------------------------------------------

    fn canvas_mouse_down(
        &mut self,
        chat: &str,
        key: &str,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.prevent_default();
        self.close_canvas_menu(cx);
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(camera) = canvas.camera else {
            return;
        };
        let local = canvas.local(event.position);
        if let Some(ix) = cm::hit_frame(&canvas.frames, &camera, local, LABEL_HEIGHT) {
            let frame = canvas.frames[ix].clone();
            canvas.selection = Some(frame.id.clone());
            if event.click_count >= 2 {
                canvas.drag = None;
                self.open_canvas_frame(chat, key, &frame.id, cx);
                return;
            }
            canvas.drag = Some(Drag::Frame {
                id: frame.id,
                start: event.position,
                origin: (frame.rect.x, frame.rect.y),
                offset: (0.0, 0.0),
                moved: false,
            });
        } else if let Some(ix) =
            cm::hit_group_label(&canvas.doc.groups, &camera, local, group_chip_size)
        {
            let group = canvas.doc.groups[ix].clone();
            canvas.selection = None;
            canvas.drag = Some(Drag::Group {
                members: cm::frames_in_group(&canvas.frames, &group.rect)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                id: group.id,
                start: event.position,
                origin: (group.rect.x, group.rect.y),
                offset: (0.0, 0.0),
                moved: false,
            });
        } else {
            canvas.selection = None;
            canvas.drag = Some(Drag::Pan {
                start: event.position,
                pan: camera.pan,
            });
        }
        cx.notify();
    }

    fn canvas_drag_to(&mut self, key: &str, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(camera) = canvas.camera.as_mut() else {
            return;
        };
        let zoom = camera.zoom.max(0.01);
        match &mut canvas.drag {
            Some(Drag::Pan { start, pan }) => {
                camera.pan = (
                    pan.0 + f32::from(position.x - start.x),
                    pan.1 + f32::from(position.y - start.y),
                );
            }
            Some(Drag::Frame {
                start,
                origin,
                offset,
                moved,
                ..
            })
            | Some(Drag::Group {
                start,
                origin,
                offset,
                moved,
                ..
            }) => {
                let dx = f32::from(position.x - start.x);
                let dy = f32::from(position.y - start.y);
                if !*moved && dx.hypot(dy) < DRAG_THRESHOLD {
                    return;
                }
                *moved = true;
                // Previewed where it will land: on the snap grid.
                *offset = (
                    cm::snap(origin.0 + dx / zoom) - origin.0,
                    cm::snap(origin.1 + dy / zoom) - origin.1,
                );
            }
            None => return,
        }
        cx.notify();
    }

    fn canvas_drag_end(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(drag) = self
            .design
            .projects
            .get_mut(key)
            .and_then(|canvas| canvas.drag.take())
        else {
            return;
        };
        match drag {
            Drag::Frame {
                id,
                origin,
                offset,
                moved: true,
                ..
            } if offset != (0.0, 0.0) => {
                let to = (origin.0 + offset.0, origin.1 + offset.1);
                tracing::info!(frame = %id, x = to.0, y = to.1, "design canvas frame moved");
                self.edit_canvas(
                    key,
                    move |doc, frames| cm::move_frame(doc, frames, &id, to),
                    cx,
                );
            }
            Drag::Group {
                id,
                offset,
                moved: true,
                ..
            } if offset != (0.0, 0.0) => {
                self.edit_canvas(
                    key,
                    move |doc, frames| cm::move_group(doc, frames, &id, offset),
                    cx,
                );
            }
            _ => {}
        }
        cx.notify();
    }

    fn canvas_context_menu(
        &mut self,
        chat: &str,
        key: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(canvas) = self.design.projects.get_mut(key) else {
            return;
        };
        let Some(camera) = canvas.camera else {
            return;
        };
        canvas.drag = None;
        let local = canvas.local(position);
        let frame = cm::hit_frame(&canvas.frames, &camera, local, LABEL_HEIGHT)
            .map(|ix| canvas.frames[ix].id.clone());
        canvas.selection = frame.clone();
        self.design.canvas_menu.open(CanvasMenu {
            project: key.to_string(),
            chat: chat.to_string(),
            frame,
            position,
        });
        cx.notify();
    }

    pub(super) fn close_canvas_menu(&mut self, cx: &mut Context<Self>) {
        if self.design.canvas_menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.design.canvas_menu);
            cx.notify();
        }
    }

    // ---- actions --------------------------------------------------------------------

    /// Show a frame's design at its viewport in Page mode.
    fn open_canvas_frame(&mut self, chat: &str, key: &str, id: &str, cx: &mut Context<Self>) {
        let Some(frame) = self
            .design
            .projects
            .get(key)
            .and_then(|canvas| canvas.frame(id))
            .cloned()
        else {
            return;
        };
        if let Some(state) = self.design.chats.get_mut(chat) {
            state.canvas = false;
        }
        self.close_design_comment(chat, cx);
        if let Some(view) = self.design_view(chat).cloned() {
            view.update(cx, |view, cx| {
                if view.path() == Some(frame.path.as_str()) && view.error().is_none() {
                    view.set_viewport(frame.viewport, cx);
                } else {
                    view.open(&frame.path, Some(frame.viewport), cx);
                }
            });
        }
        cx.notify();
    }

    fn add_canvas_viewport(
        &mut self,
        key: &str,
        id: &str,
        viewport: Viewport,
        cx: &mut Context<Self>,
    ) {
        let source = id.to_string();
        if self.edit_canvas(
            key,
            move |doc, frames| cm::add_viewport(doc, frames, &source, viewport).is_some(),
            cx,
        ) && let Some(canvas) = self.design.projects.get_mut(key)
        {
            // The new frame is the last entry; select and show it.
            canvas.selection = canvas.doc.frames.last().map(|frame| frame.id.clone());
            if let (Some(selected), Some(view), Some(camera)) = (
                canvas.selection.clone(),
                canvas.view_size(),
                canvas.camera.as_mut(),
            ) && let Some(frame) = canvas.frames.iter().find(|f| f.id == selected)
            {
                let screen = camera.rect_to_screen(frame.rect);
                if screen.right() > view.0 || screen.x < 0.0 {
                    camera.pan.0 -= screen.right() - view.0 + FIT_PADDING;
                }
            }
        }
    }

    fn remove_canvas_frame(&mut self, key: &str, id: &str, cx: &mut Context<Self>) {
        let target = id.to_string();
        let label = self
            .design
            .projects
            .get(key)
            .and_then(|canvas| canvas.frame(id))
            .map(|frame| frame.file_name().to_string());
        if self.edit_canvas(
            key,
            move |doc, frames| cm::remove_frame(doc, frames, &target),
            cx,
        ) && let Some(label) = label
        {
            crate::toast::info(
                cx,
                format!("Removed {label} from the canvas; the file is still there"),
            );
        }
    }

    fn show_hidden_designs(&mut self, key: &str, cx: &mut Context<Self>) {
        self.edit_canvas(key, |doc, _| cm::show_hidden(doc), cx);
    }

    /// Reload: read canvas.json again and redo every thumbnail.
    fn reload_canvas(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(canvas) = self.design.projects.get_mut(key) {
            canvas.generation += 1;
            canvas.read = false;
            canvas.hash = None;
        }
        self.read_canvas(key, cx);
        cx.notify();
    }

    /// A comment on a whole frame, in the comment box next to it.
    fn comment_on_canvas_frame(&mut self, chat: &str, key: &str, id: &str, cx: &mut Context<Self>) {
        let Some(frame) = self
            .design
            .projects
            .get(key)
            .and_then(|canvas| canvas.frame(id))
            .cloned()
        else {
            return;
        };
        if let Some(canvas) = self.design.projects.get_mut(key) {
            canvas.selection = Some(frame.id.clone());
        }
        self.open_design_comment_on(
            chat,
            frame.path.clone(),
            CommentAnchor::Frame {
                project: key.to_string(),
                frame: frame.id.clone(),
                viewport: frame.viewport,
            },
            "Comment on this frame…",
            cx,
        );
    }

    /// Where a frame is on screen (window coordinates), for the comment box.
    pub(super) fn canvas_frame_window_rect(
        &self,
        key: &str,
        id: &str,
    ) -> Option<(gpui::Bounds<Pixels>, gpui::Bounds<Pixels>)> {
        let canvas = self.design.projects.get(key)?;
        let bounds = canvas.bounds.get()?;
        let camera = canvas.camera?;
        let frame = canvas.frame(id)?;
        let rect = camera.rect_to_screen(frame.rect);
        Some((
            gpui::Bounds::new(
                gpui::point(bounds.origin.x + px(rect.x), bounds.origin.y + px(rect.y)),
                gpui::size(px(rect.width), px(rect.height)),
            ),
            bounds,
        ))
    }

    // ---- rendering --------------------------------------------------------------------

    pub(super) fn render_canvas_toolbar(
        &mut self,
        chat: &str,
        key: Option<&str>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::of(cx).clone();
        let muted = theme.text_muted;
        let toggle = self.render_design_mode_toggle(chat, true, cx);
        let canvas = key.and_then(|key| self.design.projects.get(key));
        let title = canvas
            .map(|canvas| {
                let count = canvas.frames.len();
                format!(
                    "{} · {count} frame{}",
                    canvas.name,
                    if count == 1 { "" } else { "s" }
                )
            })
            .unwrap_or_else(|| "Canvas".into());
        let zoom = canvas
            .and_then(|canvas| canvas.camera)
            .map(|camera| camera.zoom)
            .unwrap_or(1.0);
        let pending = canvas.map(ProjectCanvas::pending_renders).unwrap_or(0);
        let key = key.map(str::to_owned);
        let button = |id: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(id)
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
        let on = |action: fn(&mut Shell, &str, &mut Context<Shell>)| {
            let key = key.clone();
            cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, _, cx| {
                if let Some(key) = &key {
                    action(this, key, cx);
                }
            })
        };
        let zoom_group = div()
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .flex_none()
            .p(px(2.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .bg(crate::theme::ink(0.035))
            .flex()
            .items_center()
            .gap(px(1.0))
            .child(
                zoom_segment("design-canvas-zoom-out", &theme)
                    .aria_label("Zoom out")
                    .tooltip(crate::settings::widgets::text_tooltip("Zoom out"))
                    .on_click(on(|this, key, cx| this.canvas_zoom_by_step(key, -1, cx)))
                    .child(icon(icons::MINUS).size(px(12.0)).text_color(muted)),
            )
            .child(
                zoom_segment("design-canvas-zoom-reset", &theme)
                    .min_w(px(44.0))
                    .aria_label("Zoom to 100%")
                    .tooltip(crate::settings::widgets::text_tooltip("Zoom to 100%"))
                    .on_click(on(|this, key, cx| this.canvas_zoom_by_step(key, 0, cx)))
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text)
                    .child(SharedString::from(format!("{}%", (zoom * 100.0).round()))),
            )
            .child(
                zoom_segment("design-canvas-zoom-in", &theme)
                    .aria_label("Zoom in")
                    .tooltip(crate::settings::widgets::text_tooltip("Zoom in"))
                    .on_click(on(|this, key, cx| this.canvas_zoom_by_step(key, 1, cx)))
                    .child(icon(icons::PLUS).size(px(12.0)).text_color(muted)),
            );
        crate::surface_chrome::toolbar(&theme)
            .child(toggle)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(4.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::ui_rems(12.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text)
                            .child(SharedString::from(title)),
                    )
                    .when(pending > 0, |el| {
                        el.child(
                            crate::loaders::ring_spinner("design-canvas-rendering", 10.0, muted)
                                .into_any_element(),
                        )
                    }),
            )
            .child(zoom_group)
            .child(
                button("design-canvas-fit", icons::EXPAND_ARROWS, "Fit all")
                    .on_click(on(|this, key, cx| this.canvas_fit_all(key, cx))),
            )
            .child(
                button("design-canvas-reload", icons::REFRESH, "Reload")
                    .on_click(on(|this, key, cx| this.reload_canvas(key, cx))),
            )
    }

    /// The board: groups, frames (thumbnails), labels, the menu.
    pub(super) fn render_design_canvas(
        &mut self,
        chat: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let dark = theme.appearance.is_dark();
        // The first view of a project fits everything, once its file and
        // listing are in.
        if let Some(canvas) = self.design.projects.get_mut(key)
            && canvas.camera.is_none()
            && canvas.read
            && canvas.designs.is_some()
            && let Some(camera) = canvas.fit_camera()
        {
            canvas.camera = Some(camera);
        }
        self.pump_canvas_renders(key, cx);
        let weak = cx.weak_entity();
        let menu = self.render_canvas_menu(key, cx);
        let Some(canvas) = self.design.projects.get(key) else {
            return design_note(&theme, None, "Loading the canvas…", None);
        };
        let board_bg = if dark {
            theme.wash(0.025)
        } else {
            theme.ink(0.035)
        };
        let dot = if dark {
            theme.wash(0.09)
        } else {
            theme.ink(0.13)
        };
        let page_bg = if dark {
            theme.wash(0.06)
        } else {
            gpui::white()
        };
        let camera = canvas.camera;
        let dragging = canvas.drag.is_some();
        let panning = matches!(canvas.drag, Some(Drag::Pan { .. }));
        let measured = canvas.bounds.clone();
        let project = key.to_string();
        let chat_id = chat.to_string();
        let mut board = div()
            .id("design-canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(board_bg)
            .when(panning, |el| el.cursor(gpui::CursorStyle::ClosedHand))
            .on_mouse_down(MouseButton::Left, {
                let (chat, project) = (chat_id.clone(), project.clone());
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.canvas_mouse_down(&chat, &project, event, window, cx)
                })
            })
            .on_mouse_down(MouseButton::Right, {
                let (chat, project) = (chat_id.clone(), project.clone());
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    this.canvas_context_menu(&chat, &project, event.position, cx)
                })
            })
            .on_scroll_wheel({
                let project = project.clone();
                cx.listener(move |this, event: &gpui::ScrollWheelEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.canvas_wheel(&project, event, cx)
                })
            })
            .on_pinch({
                let project = project.clone();
                cx.listener(move |this, event: &gpui::PinchEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.canvas_pinch(&project, event, cx)
                })
            })
            .child(
                gpui::canvas(
                    {
                        let weak = weak.clone();
                        move |bounds, window, cx| {
                            if measured.get() != Some(bounds) {
                                measured.set(Some(bounds));
                                let weak = weak.clone();
                                window.defer(cx, move |_, cx| {
                                    let _ = weak.update(cx, |_, cx| cx.notify());
                                });
                            }
                        }
                    },
                    {
                        let project = project.clone();
                        move |bounds, _, window, _| {
                            if let Some(camera) = camera {
                                paint_grid(window, bounds, camera, dot);
                            }
                            if !dragging {
                                return;
                            }
                            // Keep a drag going outside the board.
                            let moves = (weak.clone(), project.clone());
                            window.on_mouse_event(
                                move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                                    if phase != gpui::DispatchPhase::Bubble {
                                        return;
                                    }
                                    let (weak, project) = &moves;
                                    let position = event.position;
                                    let released = event.pressed_button.is_none();
                                    let _ = weak.update(cx, |this, cx| {
                                        if released {
                                            this.canvas_drag_end(project, cx);
                                        } else {
                                            this.canvas_drag_to(project, position, cx);
                                        }
                                    });
                                },
                            );
                            let ups = (weak.clone(), project.clone());
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                                if phase != gpui::DispatchPhase::Bubble {
                                    return;
                                }
                                let (weak, project) = &ups;
                                let _ =
                                    weak.update(cx, |this, cx| this.canvas_drag_end(project, cx));
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        let Some(camera) = camera else {
            let note = if let Some(error) = canvas.error.as_ref().filter(|_| canvas.read) {
                design_note(&theme, Some("Couldn’t open the canvas"), error, None)
            } else {
                design_note(&theme, None, "Loading the canvas…", None)
            };
            return board.child(note).children(menu).into_any_element();
        };
        let view = canvas.view_size().unwrap_or((800.0, 600.0));
        let screen = cm::Rect::new(
            -CULL_MARGIN,
            -CULL_MARGIN,
            view.0 + 2.0 * CULL_MARGIN,
            view.1 + 2.0 * CULL_MARGIN,
        );
        // Where things are drawn while dragged.
        let (moving, offset): (Vec<&str>, (f32, f32)) = match &canvas.drag {
            Some(Drag::Frame {
                id,
                offset,
                moved: true,
                ..
            }) => (vec![id.as_str()], *offset),
            Some(Drag::Group {
                members,
                offset,
                moved: true,
                ..
            }) => (members.iter().map(String::as_str).collect(), *offset),
            _ => (Vec::new(), (0.0, 0.0)),
        };
        let moving_group = match &canvas.drag {
            Some(Drag::Group {
                id,
                offset,
                moved: true,
                ..
            }) => Some((id.as_str(), *offset)),
            _ => None,
        };
        for (ix, group) in canvas.doc.groups.iter().enumerate() {
            let mut rect = group.rect;
            if let Some((id, (dx, dy))) = moving_group
                && id == group.id
            {
                rect = rect.translate(dx, dy);
            }
            let mut r = camera.rect_to_screen(rect);
            r.y -= GROUP_LABEL_ROOM;
            r.height += GROUP_LABEL_ROOM;
            if !r.inflate(GROUP_CHIP_HEIGHT).intersects(&screen) {
                continue;
            }
            board = board.child(render_group(ix, &group.label, r, &theme, camera.zoom));
        }
        let mut order: Vec<usize> = (0..canvas.frames.len()).collect();
        // Selected and dragged frames on top.
        order.sort_by_key(|ix| {
            let frame = &canvas.frames[*ix];
            (
                moving.contains(&frame.id.as_str()),
                canvas.selection.as_deref() == Some(frame.id.as_str()),
            )
        });
        for ix in order {
            let frame = &canvas.frames[ix];
            let mut rect = frame.rect;
            if moving.contains(&frame.id.as_str()) {
                rect = rect.translate(offset.0, offset.1);
            }
            let r = camera.rect_to_screen(rect);
            let mut with_label = r;
            with_label.y -= LABEL_HEIGHT;
            with_label.height += LABEL_HEIGHT;
            if !with_label.intersects(&screen) {
                continue;
            }
            let key = thumb_key(&frame.path, frame.viewport);
            let thumb = canvas.thumbs.get(&key);
            let generation = canvas.generation_of(&frame.path);
            let state = if frame.missing {
                FrameState::Missing
            } else {
                match thumb.map(|thumb| (&thumb.result, thumb.generation == generation)) {
                    Some((Ok(image), fresh)) => FrameState::Image(image.clone(), !fresh),
                    Some((Err(error), true)) => FrameState::Failed(error.clone()),
                    _ => FrameState::Rendering,
                }
            };
            let selected = canvas.selection.as_deref() == Some(frame.id.as_str());
            let more = {
                let (chat, project, frame) = (chat_id.clone(), project.clone(), frame.id.clone());
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    if let Some(canvas) = this.design.projects.get_mut(&project) {
                        canvas.selection = Some(frame.clone());
                        canvas.drag = None;
                    }
                    if this
                        .design
                        .canvas_menu
                        .get()
                        .is_some_and(|menu| menu.frame.as_deref() == Some(frame.as_str()))
                    {
                        this.close_canvas_menu(cx);
                        return;
                    }
                    this.design.canvas_menu.open(CanvasMenu {
                        project: project.clone(),
                        chat: chat.clone(),
                        frame: Some(frame.clone()),
                        position: event.position,
                    });
                    cx.notify();
                })
            };
            board = board.child(render_frame(
                ix, frame, r, state, selected, page_bg, &theme, more,
            ));
        }
        if canvas.frames.is_empty() && canvas.read && canvas.designs.is_some() {
            board = board.child(design_note(
                &theme,
                Some("Nothing on the canvas yet"),
                "Every design under designs/ shows up here, side by side. Arrange them by \
                 dragging; the layout is saved to designs/canvas.json in the repo.",
                Some("Try /design-canvas a pricing page with three plans"),
            ));
        }
        // Notes along the bottom: a broken file, removed designs.
        let hidden = cm::hidden_paths(&canvas.doc).len();
        let mut notes = div()
            .absolute()
            .left(px(12.0))
            .bottom(px(12.0))
            .right(px(12.0))
            .flex()
            .flex_wrap()
            .gap(px(8.0));
        let mut any_note = false;
        if let Some(error) = &canvas.error {
            any_note = true;
            notes = notes.child(
                canvas_chip(&theme)
                    .id("design-canvas-error")
                    .max_w(px(520.0))
                    .child(
                        icon(icons::DANGER_TRIANGLE)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(theme.warning),
                    )
                    .child(div().min_w_0().truncate().child(SharedString::from(
                        if error.starts_with("Couldn’t") {
                            error.clone()
                        } else {
                            format!(
                                "{} can’t be read, so the layout can’t change: {error}",
                                cm::CANVAS_PATH
                            )
                        },
                    ))),
            );
        }
        if hidden > 0 {
            any_note = true;
            let project = project.clone();
            notes = notes.child(
                canvas_chip(&theme)
                    .id("design-canvas-hidden")
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_raised_hover))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.show_hidden_designs(&project, cx)),
                    )
                    .child(
                        icon(icons::EYE_CLOSED)
                            .size(px(12.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(SharedString::from(format!(
                        "{hidden} design{} removed from the canvas",
                        if hidden == 1 { "" } else { "s" }
                    )))
                    .child(
                        div()
                            .text_color(theme.text)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Show"),
                    ),
            );
        }
        board
            .when(any_note, |el| el.child(notes))
            .children(menu)
            .into_any_element()
    }

    fn render_canvas_menu(&mut self, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.design.canvas_menu.get()?.clone();
        if menu.project != key {
            return None;
        }
        let closing = self.design.canvas_menu.closing_since();
        let theme = Theme::of(cx).clone();
        let muted = theme.text_muted;
        let canvas = self.design.projects.get(key)?;
        let row = |id: &'static str, glyph: &'static str, label: String, enabled: bool| {
            popover::menu_row(&theme, false, id)
                .id(id)
                .when(!enabled, |el| el.opacity(0.45).cursor_default())
                .child(icon(glyph).size(px(13.0)).text_color(muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(label)),
                )
        };
        let mut rows = div().flex().flex_col().gap(px(2.0));
        match menu.frame.as_ref().and_then(|id| canvas.frame(id)).cloned() {
            Some(frame) => {
                let action = |act: fn(
                    &mut Shell,
                    &CanvasMenu,
                    &BoardFrame,
                    &mut Window,
                    &mut Context<Shell>,
                )| {
                    let (menu, frame) = (menu.clone(), frame.clone());
                    cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, window, cx| {
                        this.close_canvas_menu(cx);
                        act(this, &menu, &frame, window, cx);
                    })
                };
                rows = rows
                    .child(
                        div()
                            .px(px(8.0))
                            .pt(px(6.0))
                            .pb(px(4.0))
                            .truncate()
                            .text_size(crate::typography::ui_rems(11.5))
                            .text_color(muted)
                            .child(SharedString::from(format!(
                                "{} · {}",
                                frame.file_name(),
                                cm::viewport_title(frame.viewport)
                            ))),
                    )
                    .child(
                        row(
                            "design-canvas-open",
                            icons::ARROW_UP_RIGHT,
                            "Open".into(),
                            true,
                        )
                        .on_click(action(|this, menu, frame, _, cx| {
                            this.open_canvas_frame(&menu.chat, &menu.project, &frame.id, cx)
                        })),
                    )
                    .child(popover::menu_separator())
                    .child(popover::menu_heading(&theme, "Add viewport"));
                for (id, viewport, glyph) in [
                    (
                        "design-canvas-add-desktop",
                        Viewport::Desktop,
                        icons::MONITOR,
                    ),
                    ("design-canvas-add-tablet", Viewport::Tablet, icons::LAPTOP),
                    (
                        "design-canvas-add-mobile",
                        Viewport::Mobile,
                        icons::SMARTPHONE,
                    ),
                ] {
                    let exists = canvas
                        .frames
                        .iter()
                        .any(|f| f.path == frame.path && f.viewport == viewport);
                    let mut entry = row(id, glyph, cm::viewport_title(viewport), !exists);
                    if exists {
                        entry = entry.child(icon(icons::CHECK).size(px(12.0)).text_color(muted));
                    } else {
                        entry = entry.on_click({
                            let (menu, frame) = (menu.clone(), frame.clone());
                            cx.listener(move |this: &mut Shell, _: &gpui::ClickEvent, _, cx| {
                                this.close_canvas_menu(cx);
                                this.add_canvas_viewport(&menu.project, &frame.id, viewport, cx);
                            })
                        });
                    }
                    rows = rows.child(entry);
                }
                rows = rows
                    .child(popover::menu_separator())
                    .child(
                        row(
                            "design-canvas-comment",
                            icons::CHAT_ROUND_LINE,
                            "Comment on frame".into(),
                            true,
                        )
                        .on_click(action(|this, menu, frame, _, cx| {
                            this.comment_on_canvas_frame(&menu.chat, &menu.project, &frame.id, cx)
                        })),
                    )
                    .child(
                        row(
                            "design-canvas-implement",
                            icons::MAGIC_STICK_3,
                            "Implement this".into(),
                            true,
                        )
                        .on_click(action(|this, _, frame, window, cx| {
                            this.implement_design_path(&frame.path, window, cx)
                        })),
                    )
                    .child(popover::menu_separator())
                    .child(
                        row(
                            "design-canvas-remove",
                            icons::TRASH_BIN_MINIMALISTIC,
                            "Remove from canvas".into(),
                            true,
                        )
                        .on_click(action(|this, menu, frame, _, cx| {
                            this.remove_canvas_frame(&menu.project, &frame.id, cx)
                        })),
                    );
            }
            None => {
                let hidden = cm::hidden_paths(&canvas.doc).len();
                let project = menu.project.clone();
                rows = rows.child(
                    row(
                        "design-canvas-menu-fit",
                        icons::EXPAND_ARROWS,
                        "Fit all".into(),
                        true,
                    )
                    .on_click(cx.listener({
                        let project = project.clone();
                        move |this, _, _, cx| {
                            this.close_canvas_menu(cx);
                            this.canvas_fit_all(&project, cx);
                        }
                    })),
                );
                if hidden > 0 {
                    rows = rows.child(
                        row(
                            "design-canvas-menu-show",
                            icons::EYE,
                            format!(
                                "Show {hidden} removed design{}",
                                if hidden == 1 { "" } else { "s" }
                            ),
                            true,
                        )
                        .on_click(cx.listener({
                            let project = project.clone();
                            move |this, _, _, cx| {
                                this.close_canvas_menu(cx);
                                this.show_hidden_designs(&project, cx);
                            }
                        })),
                    );
                }
                rows = rows.child(
                    row(
                        "design-canvas-menu-reload",
                        icons::REFRESH,
                        "Reload".into(),
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_canvas_menu(cx);
                        this.reload_canvas(&project, cx);
                    })),
                );
            }
        }
        // Opaque: it hangs over the thumbnails, which would show through.
        let card = popover::popover_card(&theme)
            .bg(gpui::Hsla {
                a: 1.0,
                ..popover::surface_bg(&theme)
            })
            .w(px(216.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_canvas_menu(cx)))
            .child(rows)
            .into_any_element();
        Some(popover::menu_at(
            "design-canvas-menu",
            menu.position,
            card,
            closing,
        ))
    }

    /// Page | Canvas.
    pub(super) fn render_design_mode_toggle(
        &mut self,
        chat: &str,
        canvas: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = Theme::of(cx).clone();
        let mut group = div()
            .h(px(crate::surface_chrome::CONTROL_SIZE))
            .flex_none()
            .p(px(2.0))
            .rounded(px(crate::surface_chrome::CONTROL_RADIUS))
            .bg(crate::theme::ink(0.035))
            .flex()
            .items_center()
            .gap(px(1.0));
        for (id, label, to_canvas) in [
            ("design-surface-page", "Page", false),
            ("design-surface-canvas", "Canvas", true),
        ] {
            let selected = canvas == to_canvas;
            let owner = chat.to_string();
            group = group.child(
                zoom_segment(id, &theme)
                    .px(px(8.0))
                    .aria_selected(selected)
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(if selected {
                        theme.text
                    } else {
                        theme.text_muted
                    })
                    .when(selected, |el| el.bg(crate::theme::wash(0.12)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_design_canvas_mode(&owner, to_canvas, cx)
                    }))
                    .child(label),
            );
        }
        group
    }

    /// Switch a chat's Design surface between the page and the canvas.
    pub(in crate::shell) fn set_design_canvas_mode(
        &mut self,
        chat: &str,
        canvas: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.design.chats.get_mut(chat) else {
            return;
        };
        if state.canvas == canvas {
            return;
        }
        state.canvas = canvas;
        // A comment box belongs to the other mode.
        self.close_design_comment(chat, cx);
        self.close_canvas_menu(cx);
        if canvas {
            self.ensure_project_canvas(chat, cx);
        }
        cx.notify();
    }
}

enum FrameState {
    /// The thumbnail; `true` while a newer one renders.
    Image(Arc<gpui::Image>, bool),
    Rendering,
    Failed(String),
    Missing,
}

/// The chip's hit area: the chip and the label room under it.
fn group_chip_size(group: &cm::GroupEntry) -> (f32, f32) {
    (
        24.0 + group.label.chars().count() as f32 * 7.5,
        GROUP_CHIP_HEIGHT + GROUP_LABEL_ROOM,
    )
}

fn zoom_segment(id: &'static str, _theme: &Theme) -> gpui::Stateful<gpui::Div> {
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
        .hover(|s| s.bg(crate::theme::wash(0.06)))
}

fn canvas_chip(theme: &Theme) -> gpui::Div {
    div()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .border_1()
        .border_color(theme.border)
        .bg(gpui::Hsla {
            a: 1.0,
            ..theme.surface_raised
        })
        .shadow_sm()
        .text_size(crate::typography::ui_rems(11.5))
        .text_color(theme.text_muted)
}

fn render_group(ix: usize, label: &str, r: cm::Rect, theme: &Theme, zoom: f32) -> AnyElement {
    let radius = (16.0 * zoom).clamp(4.0, 16.0);
    div()
        .id(("design-canvas-group", ix))
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.width))
        .h(px(r.height))
        .rounded(px(radius))
        .bg(theme.accent.opacity(0.045))
        .border_1()
        .border_color(theme.accent.opacity(0.22))
        .child(
            div()
                .absolute()
                .left(px(0.0))
                .top(px(-GROUP_CHIP_HEIGHT))
                .h(px(GROUP_CHIP_HEIGHT - 4.0))
                .px(px(10.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .bg(theme.accent.opacity(0.14))
                .text_size(crate::typography::ui_rems(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(icon(icons::WIDGET).size(px(11.0)).text_color(theme.accent))
                .child(SharedString::from(label.to_string())),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    ix: usize,
    frame: &BoardFrame,
    r: cm::Rect,
    state: FrameState,
    selected: bool,
    page_bg: gpui::Hsla,
    theme: &Theme,
    more: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let group: SharedString = format!("design-canvas-frame-{ix}").into();
    // A narrow frame (a phone beside its desktop) is named by its viewport.
    let narrow = r.width < 100.0;
    let title = if narrow {
        cm::viewport_title(frame.viewport)
    } else {
        frame
            .label
            .clone()
            .unwrap_or_else(|| frame.file_name().to_string())
    };
    let detail = match &frame.label {
        _ if narrow => String::new(),
        Some(_) => format!(
            "{} · {}",
            frame.file_name(),
            cm::viewport_title(frame.viewport)
        ),
        None => cm::viewport_title(frame.viewport),
    };
    let show_label = r.width >= 56.0;
    let small = r.width.min(r.height) < 90.0;
    let body: AnyElement = match state {
        FrameState::Image(image, stale) => div()
            .size_full()
            .relative()
            .child(
                gpui::img(image)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .when(stale && !small, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .right(px(8.0))
                        .size(px(22.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::black().opacity(0.45))
                        .child(crate::loaders::ring_spinner(
                            SharedString::from(format!("design-canvas-stale-{ix}")),
                            11.0,
                            gpui::white(),
                        )),
                )
            })
            .into_any_element(),
        FrameState::Rendering => frame_placeholder(
            theme,
            small,
            Some(
                crate::loaders::ring_spinner(
                    SharedString::from(format!("design-canvas-spinner-{ix}")),
                    14.0,
                    theme.text_muted,
                )
                .into_any_element(),
            ),
            &title,
            "Rendering…",
        ),
        FrameState::Failed(error) => frame_placeholder(
            theme,
            small,
            Some(
                icon(icons::DANGER_TRIANGLE)
                    .size(px(16.0))
                    .text_color(theme.warning)
                    .into_any_element(),
            ),
            "Couldn’t render this design",
            &error,
        ),
        FrameState::Missing => frame_placeholder(
            theme,
            small,
            Some(
                icon(icons::INFO_CIRCLE)
                    .size(px(16.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
            ),
            "File not found",
            &frame.path,
        ),
    };
    let accent = theme.accent;
    let label = div()
        .h(px(LABEL_HEIGHT))
        .w_full()
        .flex_none()
        .pb(px(4.0))
        .flex()
        .items_end()
        .gap(px(6.0))
        .child(
            div()
                .min_w_0()
                .flex_none()
                .max_w(px((r.width - 24.0).max(64.0)))
                .h(px(LABEL_HEIGHT - 4.0))
                .px(px(if selected { 6.0 } else { 0.0 }))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .when(selected, |el| el.bg(theme.accent_strong))
                .text_size(crate::typography::ui_rems(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if selected {
                    theme.on_accent
                } else {
                    theme.text
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(title.clone())),
                ),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .pb(px(2.0))
                .text_size(crate::typography::ui_rems(11.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(detail)),
        )
        .child(
            div()
                .id(("design-canvas-frame-more", ix))
                .flex_none()
                .size(px(18.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label("Frame actions")
                .opacity(if selected { 1.0 } else { 0.0 })
                .group_hover(group.clone(), |s| s.opacity(1.0))
                .hover(|s| s.bg(crate::theme::wash(0.12)))
                .on_mouse_down(MouseButton::Left, more)
                .child(
                    icon(icons::MORE_HORIZONTAL)
                        .size(px(13.0))
                        .text_color(theme.text_muted),
                ),
        );
    div()
        .id(("design-canvas-frame", ix))
        .group(group)
        .absolute()
        .left(px(r.x))
        .top(px(r.y - LABEL_HEIGHT))
        .w(px(r.width))
        .h(px(r.height + LABEL_HEIGHT))
        .flex()
        .flex_col()
        .when(show_label, |el| el.child(label))
        .when(!show_label, |el| el.pt(px(LABEL_HEIGHT)))
        .child(
            div()
                .relative()
                .w_full()
                .flex_1()
                .min_h_0()
                .rounded(px(3.0))
                .overflow_hidden()
                .bg(page_bg)
                .border_1()
                .border_color(if selected { accent } else { theme.border })
                .shadow_md()
                .child(body),
        )
        .when(selected, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(-2.0))
                    .top(px(LABEL_HEIGHT - 2.0))
                    .w(px(r.width + 4.0))
                    .h(px(r.height + 4.0))
                    .rounded(px(5.0))
                    .border_2()
                    .border_color(accent),
            )
        })
        .into_any_element()
}

fn frame_placeholder(
    theme: &Theme,
    small: bool,
    glyph: Option<AnyElement>,
    title: &str,
    body: &str,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .p(px(16.0))
        .bg(theme.wash(0.03))
        .when(!small, |el| {
            el.children(glyph)
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(crate::typography::ui_rems(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(SharedString::from(title.to_string())),
                )
                .child(
                    div()
                        .max_w(px(320.0))
                        .text_center()
                        .text_size(crate::typography::ui_rems(11.5))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(body.to_string())),
                )
        })
        .into_any_element()
}

/// The board's dot grid, on the snap grid's coarsest step that stays at
/// least 20 points apart.
fn paint_grid(
    window: &mut Window,
    bounds: gpui::Bounds<Pixels>,
    camera: Camera,
    color: gpui::Hsla,
) {
    let step = cm::grid_step(camera.zoom, 20.0) * camera.zoom;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if step <= 0.0 || (width / step) * (height / step) > MAX_GRID_DOTS {
        return;
    }
    let start_x = camera.pan.0.rem_euclid(step);
    let start_y = camera.pan.1.rem_euclid(step);
    let size = 1.5;
    let mut y = start_y;
    while y < height {
        let mut x = start_x;
        while x < width {
            window.paint_quad(gpui::fill(
                gpui::Bounds::new(
                    gpui::point(
                        bounds.origin.x + px(x - size / 2.0),
                        bounds.origin.y + px(y - size / 2.0),
                    ),
                    gpui::size(px(size), px(size)),
                ),
                color,
            ));
            x += step;
        }
        y += step;
    }
}

#[cfg(feature = "design-fixture")]
impl Shell {
    pub fn fixture_design_canvas(&mut self, on: bool, cx: &mut Context<Self>) {
        let chat = self.active_chat.clone();
        self.set_design_canvas_mode(&chat, on, cx);
    }

    fn fixture_project(&self, cx: &App) -> Option<String> {
        self.design_project_key(&self.active_chat, cx)
    }

    /// The board's frames: id, path, viewport and whether its thumbnail is
    /// drawn and current.
    pub fn fixture_canvas_frames(&self, cx: &App) -> Vec<(String, String, String, bool)> {
        let Some(canvas) = self
            .fixture_project(cx)
            .and_then(|key| self.design.projects.get(&key))
        else {
            return Vec::new();
        };
        canvas
            .frames
            .iter()
            .map(|frame| {
                let ready = canvas
                    .thumbs
                    .get(&thumb_key(&frame.path, frame.viewport))
                    .is_some_and(|thumb| {
                        thumb.result.is_ok()
                            && thumb.generation == canvas.generation_of(&frame.path)
                    });
                (
                    frame.id.clone(),
                    frame.path.clone(),
                    cm::viewport_name(frame.viewport),
                    ready,
                )
            })
            .collect()
    }

    /// Thumbnails still to render among the frames in view.
    pub fn fixture_canvas_pending(&self, cx: &App) -> usize {
        let Some(canvas) = self
            .fixture_project(cx)
            .and_then(|key| self.design.projects.get(&key))
        else {
            return usize::MAX;
        };
        let (Some(camera), Some(view)) = (canvas.camera, canvas.view_size()) else {
            return usize::MAX;
        };
        let visible = camera.visible(view);
        canvas
            .frames
            .iter()
            .filter(|frame| !frame.missing && frame.rect.intersects(&visible))
            .filter(|frame| {
                canvas
                    .thumbs
                    .get(&thumb_key(&frame.path, frame.viewport))
                    .is_none_or(|thumb| thumb.generation != canvas.generation_of(&frame.path))
            })
            .count()
    }

    /// A frame's centre (and its label's) in window coordinates.
    pub fn fixture_canvas_frame_point(
        &self,
        id: &str,
        cx: &App,
    ) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let key = self.fixture_project(cx)?;
        let (rect, _) = self.canvas_frame_window_rect(&key, id)?;
        Some((
            rect.center(),
            gpui::point(
                rect.origin.x + px(8.0),
                rect.origin.y - px(LABEL_HEIGHT / 2.0),
            ),
        ))
    }

    /// A frame's board position.
    pub fn fixture_canvas_frame_position(&self, id: &str, cx: &App) -> Option<(f32, f32)> {
        let key = self.fixture_project(cx)?;
        let frame = self.design.projects.get(&key)?.frame(id)?;
        Some((frame.rect.x, frame.rect.y))
    }

    pub fn fixture_canvas_camera(&self, cx: &App) -> Option<(f32, f32, f32)> {
        let key = self.fixture_project(cx)?;
        let camera = self.design.projects.get(&key)?.camera?;
        Some((camera.pan.0, camera.pan.1, camera.zoom))
    }

    pub fn fixture_canvas_zoom(
        &mut self,
        zoom: f32,
        center_on: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.fixture_project(cx) else {
            return;
        };
        if let Some(canvas) = self.design.projects.get_mut(&key)
            && let Some(view) = canvas.view_size()
        {
            let rect =
                center_on.and_then(|id| canvas.frames.iter().find(|f| f.id == id).map(|f| f.rect));
            if let Some(camera) = canvas.camera.as_mut() {
                camera.zoom_at((view.0 / 2.0, view.1 / 2.0), zoom);
                if let Some(rect) = rect {
                    camera.center_on(rect, view);
                }
            }
        }
        cx.notify();
    }

    pub fn fixture_canvas_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.fixture_project(cx) {
            self.canvas_fit_all(&key, cx);
        }
    }

    pub fn fixture_canvas_selection(&self, cx: &App) -> Option<String> {
        let key = self.fixture_project(cx)?;
        self.design.projects.get(&key)?.selection.clone()
    }

    pub fn fixture_canvas_menu_open(&self) -> bool {
        self.design.canvas_menu.get().is_some()
    }

    /// The frame menu's actions, as its rows do.
    pub fn fixture_canvas_action(
        &mut self,
        action: &str,
        frame: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = self.active_chat.clone();
        let Some(key) = self.fixture_project(cx) else {
            return;
        };
        self.close_canvas_menu(cx);
        match action {
            "open" => self.open_canvas_frame(&chat, &key, frame, cx),
            "desktop" => self.add_canvas_viewport(&key, frame, Viewport::Desktop, cx),
            "tablet" => self.add_canvas_viewport(&key, frame, Viewport::Tablet, cx),
            "mobile" => self.add_canvas_viewport(&key, frame, Viewport::Mobile, cx),
            "comment" => self.comment_on_canvas_frame(&chat, &key, frame, cx),
            "implement" => {
                if let Some(path) = self
                    .design
                    .projects
                    .get(&key)
                    .and_then(|canvas| canvas.frame(frame))
                    .map(|f| f.path.clone())
                {
                    self.implement_design_path(&path, window, cx);
                }
            }
            "remove" => self.remove_canvas_frame(&key, frame, cx),
            "show-hidden" => self.show_hidden_designs(&key, cx),
            other => eprintln!("unknown canvas action {other}"),
        }
    }

    pub fn fixture_design_canvas_on(&self, cx: &App) -> bool {
        self.design
            .chats
            .get(&self.active_chat)
            .is_some_and(|chat| chat.canvas)
            && self.fixture_project(cx).is_some()
    }

    pub fn fixture_collapse_sidebar(&mut self, cx: &mut Context<Self>) {
        if !self.settings.sidebar_collapsed {
            self.toggle_sidebar(cx);
        }
    }

    pub fn fixture_toggle_pane_expand(&mut self, cx: &mut Context<Self>) {
        self.toggle_right_pane_expand(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_comments_cite_the_whole_page_at_the_viewport() {
        assert_eq!(
            frame_selector(Viewport::Mobile),
            "body (whole page, mobile 390 px)"
        );
        assert_eq!(
            frame_selector(Viewport::Fit),
            "body (whole page, desktop 1440 px)"
        );
        assert_eq!(
            frame_selector(Viewport::Width(1280)),
            "body (whole page, width 1280 px)"
        );
    }
}
