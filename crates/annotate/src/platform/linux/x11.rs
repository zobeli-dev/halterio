//! X11: the pointer polled with `QueryPointer`, RandR's monitors as the
//! displays, and the screen read from the X server.
//!
//! Screenshots leave Annotate's own windows out. The X server has no
//! "everything but these windows" capture, so a sample is the root window's
//! pixels (what's on screen, Annotate's windows included) with the parts
//! under Annotate's windows put back from the windows below them:
//!
//! - Annotate's windows are shaped (the ink overlay to its strokes, the
//!   capsule to its pill), so the parts to put back are small. Their shape
//!   rectangles mark tiles of the display.
//! - Every other top-level window's own pixels are readable even where
//!   something covers it, because it's redirected (Composite): by the
//!   compositing manager when one runs, else automatically by this source
//!   while it records (released with its connection): other apps' opaque
//!   windows one by one, never Halterio's own (by `_NET_WM_PID`) nor 32-bit
//!   ones (the server redirects those itself).

//! - Each marked tile is redrawn from the desktop background and the windows
//!   that reach it, bottom to top, skipping Annotate's.
//!
//! Without the Composite extension the samples show Annotate's windows, as
//! Hex's X11 recordings do. The pointer is drawn in from XFixes, after Hex's
//! `crates/capture/src/linux/x11.rs` (MIT, Anomaly).
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail, ensure};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{ConnectionExt as _, SK};
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateGCAux, ImageFormat, ImageOrder, MapState, Rectangle,
    Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

use super::{Image, Input, Unavailable};
use crate::{Display, Pt};

/// Side of the tiles marked for redrawing, in pixels.
const TILE: i32 = 32;

/// `KeyButMask` bits.
const SHIFT: u16 = 1 << 0;
const CONTROL: u16 = 1 << 2;
const MOD1: u16 = 1 << 3;
const MOD4: u16 = 1 << 6;
const BUTTON1: u16 = 1 << 8;

/// The input thread's connection, kept between polls.
static INPUT: Mutex<Option<(RustConnection, Window)>> = Mutex::new(None);

fn with_input<T>(f: impl FnOnce(&RustConnection, Window) -> Option<T>) -> Option<T> {
    let mut guard = INPUT.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen].root;
        *guard = Some((conn, root));
    }
    let (conn, root) = guard.as_ref()?;
    let result = f(conn, *root);
    if result.is_none() {
        // A broken connection is opened again next time.
        *guard = None;
    }
    result
}

pub(super) fn availability() -> Result<(), Unavailable> {
    static CONNECTS: OnceLock<bool> = OnceLock::new();
    if *CONNECTS.get_or_init(|| x11rb::connect(None).is_ok()) {
        Ok(())
    } else {
        Err(Unavailable::NoSession)
    }
}

pub(super) fn input() -> Input {
    let scale = scale();
    with_input(|conn, root| {
        let pointer = conn.query_pointer(root).ok()?.reply().ok()?;
        let mask = u16::from(pointer.mask);
        Some(Input {
            pointer: Pt::new(
                f32::from(pointer.root_x) / scale,
                f32::from(pointer.root_y) / scale,
            ),
            primary_down: mask & BUTTON1 != 0,
            shift_alone: mask & SHIFT != 0 && mask & (CONTROL | MOD1 | MOD4) == 0,
        })
    })
    .unwrap_or_default()
}

pub(super) fn displays() -> Vec<Display> {
    let scale = scale();
    with_input(|conn, root| {
        let screen = conn.setup().roots.iter().find(|s| s.root == root)?;
        let whole = Display {
            id: 0,
            origin: Pt::default(),
            width: f32::from(screen.width_in_pixels) / scale,
            height: f32::from(screen.height_in_pixels) / scale,
            scale,
        };
        let monitors = conn
            .randr_query_version(1, 5)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|_| conn.randr_get_monitors(root, true).ok())
            .and_then(|c| c.reply().ok());
        let Some(monitors) = monitors.filter(|m| !m.monitors.is_empty()) else {
            return Some(vec![whole]);
        };
        // The primary monitor first, as on macOS.
        let mut list: Vec<_> = monitors.monitors.iter().collect();
        list.sort_by_key(|m| !m.primary);
        Some(
            list.into_iter()
                .map(|m| Display {
                    id: m.name,
                    origin: Pt::new(f32::from(m.x) / scale, f32::from(m.y) / scale),
                    width: f32::from(m.width) / scale,
                    height: f32::from(m.height) / scale,
                    scale,
                })
                .collect(),
        )
    })
    .unwrap_or_default()
}

/// Pixels per point, as GPUI's X11 client works it out, so points mean the
/// same here as in Annotate's windows.
pub(super) fn scale() -> f32 {
    static SCALE: OnceLock<f32> = OnceLock::new();
    *SCALE.get_or_init(|| {
        let env = std::env::var("GPUI_X11_SCALE_FACTOR").ok();
        let randr = env
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("randr"));
        if let Some(scale) = env
            .as_deref()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|s| s.is_normal() && *s > 0.0)
        {
            return scale;
        }
        with_input(|conn, root| {
            if !randr && let Some(dpi) = xft_dpi(conn, root) {
                return Some(dpi / 96.0);
            }
            randr_scale(conn, root)
        })
        .filter(|s| s.is_normal() && *s > 0.0)
        .unwrap_or(1.0)
    })
}

fn xft_dpi(conn: &RustConnection, root: Window) -> Option<f32> {
    let reply = conn
        .get_property(
            false,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            0,
            1 << 20,
        )
        .ok()?
        .reply()
        .ok()?;
    parse_xft_dpi(std::str::from_utf8(&reply.value).ok()?)
}

fn parse_xft_dpi(resources: &str) -> Option<f32> {
    resources.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim() == "Xft.dpi")
            .then(|| value.trim().parse::<f32>().ok())
            .flatten()
    })
}

/// GPUI's RandR fallback: the primary monitor's density, in twelfths.
fn randr_scale(conn: &RustConnection, root: Window) -> Option<f32> {
    conn.randr_query_version(1, 5).ok()?.reply().ok()?;
    let monitors = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
    let usable: Vec<_> = monitors
        .monitors
        .iter()
        .filter(|m| m.width_in_millimeters > 0 && m.height_in_millimeters > 0)
        .collect();
    let monitor = usable.iter().find(|m| m.primary).or(usable.first())?;
    let ppmm = ((f64::from(monitor.width) * f64::from(monitor.height))
        / (f64::from(monitor.width_in_millimeters) * f64::from(monitor.height_in_millimeters)))
    .sqrt();
    let factor = ((ppmm * (12.0 * 25.4 / 96.0)).round() / 12.0).max(1.0);
    Some(if factor <= 20.0 { factor as f32 } else { 1.0 })
}

/// A rectangle on the root window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn intersect(self, other: Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }
    fn contains(self, other: Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.x + other.w <= self.x + self.w
            && other.y + other.h <= self.y + self.h
    }
}

/// The display's tiles, in rows, and which are marked.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tiles {
    area: Rect,
    columns: i32,
    rows: i32,
    marked: Vec<bool>,
}

impl Tiles {
    pub(super) fn new(area: Rect) -> Self {
        let columns = (area.w + TILE - 1) / TILE;
        let rows = (area.h + TILE - 1) / TILE;
        Self {
            area,
            columns,
            rows,
            marked: vec![false; (columns * rows).max(0) as usize],
        }
    }

    /// Marks every tile `rect` (root pixels) touches.
    pub(super) fn mark(&mut self, rect: Rect) {
        let Some(r) = rect.intersect(self.area) else {
            return;
        };
        let (c0, r0) = ((r.x - self.area.x) / TILE, (r.y - self.area.y) / TILE);
        let (c1, r1) = (
            (r.x + r.w - 1 - self.area.x) / TILE,
            (r.y + r.h - 1 - self.area.y) / TILE,
        );
        for row in r0..=r1 {
            for column in c0..=c1 {
                self.marked[(row * self.columns + column) as usize] = true;
            }
        }
    }

    fn any(&self) -> bool {
        self.marked.iter().any(|m| *m)
    }

    /// The tile's rectangle, clipped to the area.
    fn rect(&self, index: usize) -> Rect {
        let (column, row) = (index as i32 % self.columns, index as i32 / self.columns);
        Rect {
            x: self.area.x + column * TILE,
            y: self.area.y + row * TILE,
            w: TILE,
            h: TILE,
        }
        .intersect(self.area)
        .expect("tiles are inside their area")
    }

    fn marked(&self) -> impl Iterator<Item = usize> + '_ {
        self.marked
            .iter()
            .enumerate()
            .filter(|(_, m)| **m)
            .map(|(i, _)| i)
    }

    /// The smallest rectangle around the marked tiles.
    fn bounds(&self) -> Option<Rect> {
        self.marked().map(|i| self.rect(i)).reduce(|a, b| {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x + a.w).max(b.x + b.w);
            let y1 = (a.y + a.h).max(b.y + b.h);
            Rect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            }
        })
    }

    fn holds(&self, x: i32, y: i32) -> bool {
        let (column, row) = ((x - self.area.x) / TILE, (y - self.area.y) / TILE);
        x >= self.area.x
            && y >= self.area.y
            && column < self.columns
            && row < self.rows
            && self.marked[(row * self.columns + column) as usize]
    }
}

/// A window drawn back into the marked tiles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Layer {
    pub window: Window,
    pub rect: Rect,
    /// Has an alpha channel (a 32-bit visual): blended, never hides what's below.
    pub alpha: bool,
}

/// Which windows to read back, bottom to top, for the marked tiles, and
/// whether the desktop background is needed: going down from the top, a
/// tile an opaque window covers whole needs nothing below it.
pub(super) fn plan(tiles: &Tiles, stack: &[Layer]) -> (Vec<(Layer, Rect)>, bool) {
    let mut open = tiles.clone();
    let mut layers = Vec::new();
    for layer in stack.iter().rev() {
        let mut reach = Tiles {
            marked: vec![false; open.marked.len()],
            ..open.clone()
        };
        for index in open.marked().collect::<Vec<_>>() {
            let tile = open.rect(index);
            if tile.intersect(layer.rect).is_some() {
                reach.marked[index] = true;
                if !layer.alpha && layer.rect.contains(tile) {
                    open.marked[index] = false;
                }
            }
        }
        if let Some(bounds) = reach.bounds().and_then(|b| b.intersect(layer.rect)) {
            layers.push((*layer, bounds));
        }
    }
    layers.reverse();
    (layers, open.any())
}

/// Screenshots of one display (see the module's docs).
pub(super) struct Source {
    conn: RustConnection,
    root: Window,
    /// The display in root pixels.
    area: Rect,
    /// Annotate's windows can be put back (Composite is there).
    recompose: bool,
    /// The compositing manager's overlay window, which shows everything.
    overlay: Option<Window>,
    /// No compositing manager: this source redirects windows itself.
    redirect: bool,
    /// Top-level windows looked at for redirecting (redirected or not).
    seen: std::collections::HashSet<Window>,
    cursor: bool,
    warned: bool,
}

impl Source {
    pub(super) fn new(display: Display) -> Result<Self> {
        let (conn, screen_index) = x11rb::connect(None).context("couldn’t open the X11 display")?;
        let screen = conn.setup().roots[screen_index].clone();
        ensure!(
            matches!(screen.root_depth, 24 | 32)
                && conn
                    .setup()
                    .pixmap_formats
                    .iter()
                    .any(|f| f.depth == screen.root_depth && f.bits_per_pixel == 32),
            "the X11 screen’s pixels aren’t 32-bit (depth {})",
            screen.root_depth
        );
        ensure!(
            conn.setup().image_byte_order == ImageOrder::LSB_FIRST,
            "the X11 server sends pixels in an order Annotate can’t read"
        );
        let root = screen.root;
        let s = display.scale;
        let screen_rect = Rect {
            x: 0,
            y: 0,
            w: i32::from(screen.width_in_pixels),
            h: i32::from(screen.height_in_pixels),
        };
        let area = Rect {
            x: (display.origin.x * s).round() as i32,
            y: (display.origin.y * s).round() as i32,
            w: (display.width * s).round() as i32,
            h: (display.height * s).round() as i32,
        }
        .intersect(screen_rect)
        .context("the display is off the X11 screen")?;
        let composite = conn
            .composite_query_version(0, 4)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let shape = conn
            .shape_query_version()
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let manager = compositing_manager(&conn, screen_index);
        let mut overlay = None;
        if composite && manager {
            // Its id, to skip it; released at once (the manager keeps it).
            overlay = conn
                .composite_get_overlay_window(root)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.overlay_win);
            let _ = conn.composite_release_overlay_window(root);
        }
        let cursor = conn
            .xfixes_query_version(5, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let _ = conn.flush();
        Ok(Self {
            conn,
            root,
            area,
            recompose: composite && shape,
            overlay,
            redirect: composite && !manager,
            seen: Default::default(),
            cursor,
            warned: false,
        })
        .map(|mut source| {
            source.redirect_new();
            source
        })
    }

    /// Redirects the top-level windows not looked at yet, so their pixels
    /// stay readable under Annotate's windows.
    fn redirect_new(&mut self) {
        if self.redirect {
            redirect_new(&self.conn, self.root, &mut self.seen);
        }
    }

    pub(super) fn capture(&mut self, exclude: &[u32]) -> Result<Image> {
        self.redirect_new();
        let before = self.marked(exclude);
        let Rect { x, y, w, h } = self.area;
        let image = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                x as i16,
                y as i16,
                w as u16,
                h as u16,
                !0,
            )?
            .reply()
            .context("the X server sent no image")?;
        ensure!(
            image.data.len() >= (w * h * 4) as usize,
            "the X server sent a short image"
        );
        let mut rgba = bgrx_to_rgba(&image.data[..(w * h * 4) as usize]);
        if !exclude.is_empty() {
            if self.recompose {
                let mut tiles = self.marked(exclude);
                for (index, marked) in before.marked.iter().enumerate() {
                    tiles.marked[index] |= *marked;
                }
                if tiles.any()
                    && let Err(e) = self.put_back(&tiles, exclude, &mut rgba)
                {
                    tracing::debug!(error = %e, "Annotate couldn't put back what's under its windows");
                }
            } else if !self.warned {
                self.warned = true;
                tracing::warn!(
                    "No X11 Composite or SHAPE extension: Annotate's windows show in its samples"
                );
            }
        }
        if self.cursor {
            self.draw_cursor(&mut rgba);
        }
        Ok(Image {
            width: w as u32,
            height: h as u32,
            rgba,
        })
    }

    /// The tiles under the excluded windows' shapes.
    fn marked(&self, exclude: &[u32]) -> Tiles {
        let mut tiles = Tiles::new(self.area);
        for &window in exclude {
            let Some(at) = self
                .conn
                .translate_coordinates(window, self.root, 0, 0)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            let viewable = self
                .conn
                .get_window_attributes(window)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|a| a.map_state == MapState::VIEWABLE);
            if !viewable {
                continue;
            }
            let Some(shape) = self
                .conn
                .shape_get_rectangles(window, SK::BOUNDING)
                .ok()
                .and_then(|c| c.reply().ok())
            else {
                continue;
            };
            for r in shape.rectangles {
                tiles.mark(Rect {
                    x: i32::from(at.dst_x) + i32::from(r.x),
                    y: i32::from(at.dst_y) + i32::from(r.y),
                    w: i32::from(r.width),
                    h: i32::from(r.height),
                });
            }
        }
        tiles
    }

    /// Redraws the marked tiles of `rgba` (the area's pixels) without the
    /// excluded windows.
    fn put_back(&self, tiles: &Tiles, exclude: &[u32], rgba: &mut [u8]) -> Result<()> {
        let children = self.conn.query_tree(self.root)?.reply()?.children;
        let mut stack = Vec::new();
        for window in children {
            if exclude.contains(&window) || Some(window) == self.overlay {
                continue;
            }
            let Ok(Ok(attributes)) = self.conn.get_window_attributes(window).map(|c| c.reply())
            else {
                continue;
            };
            if attributes.map_state != MapState::VIEWABLE
                || attributes.class != WindowClass::INPUT_OUTPUT
            {
                continue;
            }
            let Ok(Ok(geometry)) = self.conn.get_geometry(window).map(|c| c.reply()) else {
                continue;
            };
            let border = i32::from(geometry.border_width);
            stack.push(Layer {
                window,
                rect: Rect {
                    x: i32::from(geometry.x) + border,
                    y: i32::from(geometry.y) + border,
                    w: i32::from(geometry.width),
                    h: i32::from(geometry.height),
                },
                alpha: geometry.depth == 32,
            });
        }
        let (layers, background) = plan(tiles, &stack);
        if background && let Some(bounds) = tiles.bounds() {
            match self.background(bounds) {
                Ok(pixels) => self.paint(tiles, rgba, bounds, &pixels, false),
                Err(e) => tracing::debug!(error = %e, "no X11 desktop background"),
            }
        }
        for (layer, rect) in layers {
            // A window can close between the listing and the read.
            let Ok(Ok(image)) = self
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    layer.window,
                    (rect.x - layer.rect.x) as i16,
                    (rect.y - layer.rect.y) as i16,
                    rect.w as u16,
                    rect.h as u16,
                    !0,
                )
                .map(|c| c.reply())
            else {
                continue;
            };
            if image.data.len() < (rect.w * rect.h * 4) as usize {
                continue;
            }
            self.paint(tiles, rgba, rect, &image.data, layer.alpha);
        }
        Ok(())
    }

    /// The desktop's own pixels in `rect`: the wallpaper pixmap desktops
    /// publish, else the root window's pixels no window covers.
    fn background(&self, rect: Rect) -> Result<Vec<u8>> {
        let conn = &self.conn;
        let atom = conn.intern_atom(true, b"_XROOTPMAP_ID")?.reply()?.atom;
        if atom != 0
            && let Some(pixmap) = conn
                .get_property(false, self.root, atom, AtomEnum::PIXMAP, 0, 1)?
                .reply()?
                .value32()
                .and_then(|mut v| v.next())
                .filter(|p| *p != 0)
            && let Ok(Ok(image)) = conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    pixmap,
                    rect.x as i16,
                    rect.y as i16,
                    rect.w as u16,
                    rect.h as u16,
                    !0,
                )
                .map(|c| c.reply())
            && image.data.len() >= (rect.w * rect.h * 4) as usize
        {
            return Ok(image.data);
        }
        // The default subwindow mode (ClipByChildren) copies only the root's
        // own pixels; the rest stays black.
        let depth = conn
            .setup()
            .roots
            .iter()
            .find(|s| s.root == self.root)
            .map_or(24, |s| s.root_depth);
        let pixmap = conn.generate_id()?;
        let gc = conn.generate_id()?;
        conn.create_pixmap(depth, pixmap, self.root, rect.w as u16, rect.h as u16)?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0))?;
        let result = (|| -> Result<Vec<u8>> {
            conn.poly_fill_rectangle(
                pixmap,
                gc,
                &[Rectangle {
                    x: 0,
                    y: 0,
                    width: rect.w as u16,
                    height: rect.h as u16,
                }],
            )?;
            conn.copy_area(
                self.root,
                pixmap,
                gc,
                rect.x as i16,
                rect.y as i16,
                0,
                0,
                rect.w as u16,
                rect.h as u16,
            )?;
            let image = conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    pixmap,
                    0,
                    0,
                    rect.w as u16,
                    rect.h as u16,
                    !0,
                )?
                .reply()?;
            if image.data.len() < (rect.w * rect.h * 4) as usize {
                bail!("the X server sent a short background");
            }
            Ok(image.data)
        })();
        let _ = conn.free_gc(gc);
        let _ = conn.free_pixmap(pixmap);
        result
    }

    /// Paints `pixels` (BGRX or premultiplied BGRA rows covering `rect`) into
    /// the marked tiles of `rgba`.
    fn paint(&self, tiles: &Tiles, rgba: &mut [u8], rect: Rect, pixels: &[u8], alpha: bool) {
        let area = self.area;
        for row in 0..rect.h {
            let y = rect.y + row;
            for column in 0..rect.w {
                let x = rect.x + column;
                if !tiles.holds(x, y) {
                    continue;
                }
                let s = ((row * rect.w + column) * 4) as usize;
                let d = (((y - area.y) * area.w + (x - area.x)) * 4) as usize;
                let (b, g, r) = (pixels[s], pixels[s + 1], pixels[s + 2]);
                if alpha {
                    let a = u32::from(pixels[s + 3]);
                    let keep = 255 - a;
                    rgba[d] = (u32::from(r) + u32::from(rgba[d]) * keep / 255).min(255) as u8;
                    rgba[d + 1] =
                        (u32::from(g) + u32::from(rgba[d + 1]) * keep / 255).min(255) as u8;
                    rgba[d + 2] =
                        (u32::from(b) + u32::from(rgba[d + 2]) * keep / 255).min(255) as u8;
                } else {
                    rgba[d] = r;
                    rgba[d + 1] = g;
                    rgba[d + 2] = b;
                }
            }
        }
    }

    /// Draws the pointer in, as macOS samples show it.
    fn draw_cursor(&self, rgba: &mut [u8]) {
        let Some(cursor) = self
            .conn
            .xfixes_get_cursor_image()
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            return;
        };
        let left = i32::from(cursor.x) - i32::from(cursor.xhot) - self.area.x;
        let top = i32::from(cursor.y) - i32::from(cursor.yhot) - self.area.y;
        let (cw, ch) = (i32::from(cursor.width), i32::from(cursor.height));
        for cy in 0..ch {
            let y = top + cy;
            if !(0..self.area.h).contains(&y) {
                continue;
            }
            for cx in 0..cw {
                let x = left + cx;
                if !(0..self.area.w).contains(&x) {
                    continue;
                }
                let Some(&argb) = cursor.cursor_image.get((cy * cw + cx) as usize) else {
                    continue;
                };
                let a = argb >> 24;
                if a == 0 {
                    continue;
                }
                let at = ((y * self.area.w + x) * 4) as usize;
                let keep = 255 - a;
                for (channel, shift) in [(0, 16), (1, 8), (2, 0)] {
                    let source = (argb >> shift) & 0xff;
                    let dest = u32::from(rgba[at + channel]);
                    rgba[at + channel] = (source + dest * keep / 255).min(255) as u8;
                }
            }
        }
    }
}

/// Redirects (automatically) the root's children not in `seen` that are
/// other apps' opaque windows (see the module's docs).
fn redirect_new(conn: &RustConnection, root: Window, seen: &mut std::collections::HashSet<Window>) {
    let Ok(Ok(tree)) = conn.query_tree(root).map(|c| c.reply()) else {
        return;
    };
    let pid_atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);
    let me = std::process::id();
    for window in tree.children {
        if !seen.insert(window) {
            continue;
        }
        let opaque = conn
            .get_geometry(window)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|g| g.depth != 32);
        let ours = pid_atom.is_some_and(|atom| {
            conn.get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|p| p.value32().and_then(|mut v| v.next()))
                == Some(me)
        });
        if opaque && !ours {
            // An InputOnly window refuses; that's fine.
            let _ = conn.composite_redirect_window(window, Redirect::AUTOMATIC);
        }
    }
    let _ = conn.flush();
}

/// A compositing manager owns `_NET_WM_CM_S<screen>`.
pub(super) fn compositing_manager(conn: &RustConnection, screen: usize) -> bool {
    let name = format!("_NET_WM_CM_S{screen}");
    conn.intern_atom(false, name.as_bytes())
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|a| conn.get_selection_owner(a.atom).ok())
        .and_then(|c| c.reply().ok())
        .is_some_and(|o| o.owner != x11rb::NONE)
}

/// BGRX rows (the X server's 32-bit layout) as opaque RGBA.
fn bgrx_to_rgba(bgrx: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgrx.len());
    for px in bgrx.chunks_exact(4) {
        rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn xft_dpi_is_read_from_the_resource_database() {
        assert_eq!(
            parse_xft_dpi("Xft.antialias:\t1\nXft.dpi:\t192\n"),
            Some(192.0)
        );
        assert_eq!(parse_xft_dpi("Xcursor.size: 24\n"), None);
    }

    #[test]
    fn shapes_mark_the_tiles_they_touch_on_the_display_only() {
        let mut tiles = Tiles::new(rect(1920, 0, 100, 70));
        assert_eq!((tiles.columns, tiles.rows), (4, 3));
        tiles.mark(rect(1925, 10, 5, 5));
        tiles.mark(rect(0, 0, 50, 50)); // another display
        assert_eq!(tiles.marked().collect::<Vec<_>>(), vec![0]);
        tiles.mark(rect(2018, 66, 20, 20)); // clipped at the edge
        assert_eq!(tiles.marked().collect::<Vec<_>>(), vec![0, 11]);
        assert_eq!(tiles.rect(11), rect(2016, 64, 4, 6));
        assert!(tiles.holds(1925, 10) && !tiles.holds(1990, 10));
    }

    #[test]
    fn an_opaque_window_hides_what_is_below_it_but_a_translucent_one_does_not() {
        let mut tiles = Tiles::new(rect(0, 0, 128, 64));
        tiles.mark(rect(0, 0, 64, 32)); // tiles 0 and 1
        let wallpaper_app = Layer {
            window: 1,
            rect: rect(0, 0, 128, 64),
            alpha: false,
        };
        let terminal = Layer {
            window: 2,
            rect: rect(0, 0, 40, 40),
            alpha: false,
        };
        let glass = Layer {
            window: 3,
            rect: rect(0, 0, 128, 64),
            alpha: true,
        };
        // The terminal covers tile 0 whole; tile 1 still needs the window below.
        let (layers, background) = plan(&tiles, &[wallpaper_app, terminal]);
        assert!(!background);
        assert_eq!(
            layers,
            // Tile 0 is the terminal's alone.
            vec![
                (wallpaper_app, rect(32, 0, 32, 32)),
                (terminal, rect(0, 0, 40, 32))
            ]
        );
        // Only a translucent window: the background is needed too.
        let (layers, background) = plan(&tiles, &[glass]);
        assert!(background);
        assert_eq!(layers.len(), 1);
        // Nothing reaches the tiles: the background alone.
        let far = Layer {
            window: 4,
            rect: rect(100, 40, 10, 10),
            alpha: false,
        };
        assert_eq!(plan(&tiles, &[far]), (vec![], true));
    }
}
