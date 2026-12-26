//! The two pixel spaces of Computer Use and the maps between them.
//!
//! Screen space is the primary display in physical pixels, origin at its
//! top-left. Frame space is the image the model was last shown: a whole-screen
//! screenshot (usually downscaled) or a zoom of one region (usually upscaled).
//! Every coordinate the model sends is in the space of the latest frame.

use serde::{Deserialize, Serialize};

/// The box a whole-screen frame is fitted into. Fine targets are reached by
/// zooming, not by sending larger screenshots.
pub const MAX_IMAGE_WIDTH: u32 = 1280;
pub const MAX_IMAGE_HEIGHT: u32 = 800;
/// A zoom never magnifies more than this, so a sliver cannot become a blur.
pub const MAX_ZOOM: f64 = 8.0;
/// The smallest zoom region side, in screen pixels.
pub const MIN_ZOOM_SIDE: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl ScreenRect {
    fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }

    fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenPoint {
    pub x: i32,
    pub y: i32,
}

impl ScreenPoint {
    pub fn distance(&self, other: &ScreenPoint) -> f64 {
        let dx = (self.x - other.x) as f64;
        let dy = (self.y - other.y) as f64;
        (dx * dx + dy * dy).sqrt()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FrameKind {
    Screen,
    Zoom,
    /// One app's window, in app mode.
    App,
}

/// One image shown to the model: which screen region it covers and at what size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub id: u64,
    pub kind: FrameKind,
    pub region: ScreenRect,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GeometryError {
    #[error(
        "({x}, {y}) is outside the latest image, which is {width}x{height} pixels. \
         Coordinates are pixels of the most recent screenshot or zoom."
    )]
    OutOfBounds {
        x: f64,
        y: f64,
        width: u32,
        height: u32,
    },
    #[error("a zoom region needs a positive width and height inside the latest image")]
    EmptyZoom,
}

/// Size of the image for `width`x`height` source pixels, fitted into the
/// frame box and magnified at most `max_scale`.
pub fn fit(width: u32, height: u32, max_scale: f64) -> (u32, u32) {
    let scale = (MAX_IMAGE_WIDTH as f64 / width as f64)
        .min(MAX_IMAGE_HEIGHT as f64 / height as f64)
        .min(max_scale);
    let scaled = |side: u32| ((side as f64 * scale).round() as u32).max(1);
    (scaled(width), scaled(height))
}

impl Frame {
    /// A whole-display frame. Never upscaled.
    pub fn screen(id: u64, display: ScreenRect) -> Frame {
        let (width, height) = fit(display.width, display.height, 1.0);
        Frame {
            id,
            kind: FrameKind::Screen,
            region: display,
            width,
            height,
        }
    }

    /// The screen pixel under image pixel (`x`, `y`) of this frame: the
    /// screen pixel at the centre of the image pixel's footprint.
    pub fn to_screen(&self, x: f64, y: f64) -> Result<ScreenPoint, GeometryError> {
        let out_of_bounds = || GeometryError::OutOfBounds {
            x,
            y,
            width: self.width,
            height: self.height,
        };
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return Err(out_of_bounds());
        }
        if x >= self.width as f64 || y >= self.height as f64 {
            return Err(out_of_bounds());
        }
        let axis = |v: f64, image: u32, origin: i32, extent: u32| {
            let offset = ((v.floor() + 0.5) * extent as f64 / image as f64).floor() as i64;
            (origin as i64 + offset.clamp(0, extent as i64 - 1)) as i32
        };
        Ok(ScreenPoint {
            x: axis(x, self.width, self.region.x, self.region.width),
            y: axis(y, self.height, self.region.y, self.region.height),
        })
    }

    /// The zoom frame for a rectangle given in this frame's pixels. The
    /// rectangle is clipped to this frame and grown to [`MIN_ZOOM_SIDE`]
    /// around its centre when the screen region would be smaller.
    pub fn zoom(
        &self,
        id: u64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<Frame, GeometryError> {
        if ![x, y, width, height].iter().all(|v| v.is_finite()) || width <= 0.0 || height <= 0.0 {
            return Err(GeometryError::EmptyZoom);
        }
        let x0 = x.max(0.0);
        let y0 = y.max(0.0);
        let x1 = (x + width).min(self.width as f64);
        let y1 = (y + height).min(self.height as f64);
        if x1 <= x0 || y1 <= y0 {
            return Err(GeometryError::EmptyZoom);
        }
        let sx = self.region.width as f64 / self.width as f64;
        let sy = self.region.height as f64 / self.height as f64;
        let (left, right) = grow(
            self.region.x as i64 + (x0 * sx).floor() as i64,
            self.region.x as i64 + (x1 * sx).ceil() as i64,
            self.region.x as i64,
            self.region.right(),
        );
        let (top, bottom) = grow(
            self.region.y as i64 + (y0 * sy).floor() as i64,
            self.region.y as i64 + (y1 * sy).ceil() as i64,
            self.region.y as i64,
            self.region.bottom(),
        );
        let region = ScreenRect {
            x: left as i32,
            y: top as i32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        let (width, height) = fit(region.width, region.height, MAX_ZOOM);
        Ok(Frame {
            id,
            kind: FrameKind::Zoom,
            region,
            width,
            height,
        })
    }
}

/// Grow `[start, end)` to at least [`MIN_ZOOM_SIDE`] around its centre,
/// staying inside `[min, max)`.
fn grow(start: i64, end: i64, min: i64, max: i64) -> (i64, i64) {
    let side = (MIN_ZOOM_SIDE as i64).min(max - min);
    if end - start >= side {
        return (start.max(min), end.min(max));
    }
    let centre = (start + end) / 2;
    let start = (centre - side / 2).clamp(min, max - side);
    (start, start + side)
}

/// The 0..=65535 absolute coordinate that Windows maps back to pixel `p` of
/// an axis `extent` pixels long (`pixel = n * extent / 65536`, floored):
/// the centre of that pixel's normalized span.
#[cfg(any(windows, test))]
pub fn normalized_absolute(p: i32, extent: u32) -> i32 {
    let extent = extent.max(1) as i64;
    let p = (p as i64).clamp(0, extent - 1);
    ((2 * p + 1) * 65536 / (2 * extent)) as i32
}
