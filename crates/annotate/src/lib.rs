//! Annotate (experimental): show an agent a problem instead of describing it.
//!
//! A shortcut starts recording the display under the pointer. While it
//! records, the narration goes to the microphone, clicks are noted, and
//! holding the shortcut (or Shift alone) draws red ink that fades on screen.
//! The shortcut again finishes: the narration is transcribed with word times
//! on the dictation model (Parakeet v3, `halterio-voice`), keyframes are
//! chosen at the marks, clicks and screen changes, and a bundle is written:
//! numbered keyframes with the ink drawn in, a contact sheet, `summary.md`
//! (each keyframe's words) and `annotate.json`.
//!
//! The ideas (one key to tap and hold, keyframes cut on input events,
//! numbered chips paired with `[#N · M:SS]` text) come from Scrawl and Hex
//! (MIT, Kit Langton / Anomaly); this is a smaller, Halterio-native take on
//! them. Design: docs/design/annotate.md.

pub mod bundle;
pub mod ink;
pub mod keyframes;
pub mod platform;
pub mod recorder;
pub mod render;
pub mod summary;

use serde::{Deserialize, Serialize};

pub use bundle::{Bundle, build};
pub use recorder::{Options, Recorder, Recording};

/// A point in a display's own space: points (not pixels) from its top-left.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn distance(self, other: Pt) -> f32 {
        ((self.x - other.x).powi(2) + (self.y - other.y).powi(2)).sqrt()
    }
}

/// The recorded display. `origin` is its top-left in global points (the
/// primary display's top-left is 0,0; displays to its left are negative).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub id: u32,
    pub origin: Pt,
    pub width: f32,
    pub height: f32,
    /// Backing pixels per point.
    pub scale: f32,
}

impl Display {
    pub fn contains(&self, global: Pt) -> bool {
        global.x >= self.origin.x
            && global.y >= self.origin.y
            && global.x < self.origin.x + self.width
            && global.y < self.origin.y + self.height
    }
    pub fn local(&self, global: Pt) -> Pt {
        Pt::new(global.x - self.origin.x, global.y - self.origin.y)
    }
}

/// A line of ink: drawn while the shortcut (or Shift alone) was held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub start_ms: u64,
    pub end_ms: u64,
    pub points: Vec<Pt>,
}

impl Stroke {
    pub fn length(&self) -> f32 {
        self.points.windows(2).map(|w| w[0].distance(w[1])).sum()
    }
    /// Its bounding box: (min, max).
    pub fn bounds(&self) -> (Pt, Pt) {
        let mut min = Pt::new(f32::MAX, f32::MAX);
        let mut max = Pt::new(f32::MIN, f32::MIN);
        for p in &self.points {
            min.x = min.x.min(p.x);
            min.y = min.y.min(p.y);
            max.x = max.x.max(p.x);
            max.y = max.y.max(p.y);
        }
        (min, max)
    }
}

/// A primary-button press on the recorded display.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Click {
    pub at_ms: u64,
    pub at: Pt,
}

/// A sample of the screen kept on disk while recording. Samples are kept
/// only when the screen changed, so one stands for the screen until the next.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub at_ms: u64,
    pub path: std::path::PathBuf,
    pub grid: Grid,
}

/// A coarse luminance grid of a sample, for telling screens apart cheaply.
#[derive(Debug, Clone, PartialEq)]
pub struct Grid(pub Vec<u8>);

impl Grid {
    pub const COLUMNS: usize = 64;
    pub const ROWS: usize = 36;

    /// From tightly packed RGBA pixels.
    pub fn of(rgba: &[u8], width: usize, height: usize) -> Self {
        let mut cells = vec![0u8; Self::COLUMNS * Self::ROWS];
        if width == 0 || height == 0 {
            return Self(cells);
        }
        for row in 0..Self::ROWS {
            for column in 0..Self::COLUMNS {
                let (x0, x1) = (
                    column * width / Self::COLUMNS,
                    (column + 1) * width / Self::COLUMNS,
                );
                let (y0, y1) = (row * height / Self::ROWS, (row + 1) * height / Self::ROWS);
                // A sparse 4x4 sample per cell is plenty to see a change.
                let mut sum = 0u32;
                let mut count = 0u32;
                for sy in 0..4 {
                    let y = y0 + (y1 - y0).max(1) * sy / 4;
                    for sx in 0..4 {
                        let x = x0 + (x1 - x0).max(1) * sx / 4;
                        let i = (y.min(height - 1) * width + x.min(width - 1)) * 4;
                        let (r, g, b) = (rgba[i] as u32, rgba[i + 1] as u32, rgba[i + 2] as u32);
                        sum += (r * 299 + g * 587 + b * 114) / 1000;
                        count += 1;
                    }
                }
                cells[row * Self::COLUMNS + column] = (sum / count) as u8;
            }
        }
        Self(cells)
    }

    /// Share of cells (0–1) whose luminance moved by more than a little.
    pub fn difference(&self, other: &Grid) -> f32 {
        if self.0.len() != other.0.len() || self.0.is_empty() {
            return 1.0;
        }
        let changed = self
            .0
            .iter()
            .zip(&other.0)
            .filter(|(a, b)| a.abs_diff(**b) > 6)
            .count();
        changed as f32 / self.0.len() as f32
    }
}

pub use halterio_voice::Word;

/// `M:SS` for a time in milliseconds.
pub fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_reads_minutes_and_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(7_900), "0:07");
        assert_eq!(clock(65_000), "1:05");
    }

    #[test]
    fn grids_tell_screens_apart() {
        let (w, h) = (320, 180);
        let white = vec![255u8; w * h * 4];
        let mut half = white.clone();
        for px in half[..w * h * 2].chunks_exact_mut(4) {
            px[..3].copy_from_slice(&[0, 0, 0]);
        }
        let a = Grid::of(&white, w, h);
        let b = Grid::of(&half, w, h);
        assert_eq!(a.difference(&a), 0.0);
        let d = a.difference(&b);
        assert!((0.45..=0.55).contains(&d), "{d}");
    }

    #[test]
    fn displays_map_global_points_to_local() {
        let d = Display {
            id: 1,
            origin: Pt::new(-1440.0, 0.0),
            width: 1440.0,
            height: 900.0,
            scale: 2.0,
        };
        assert!(d.contains(Pt::new(-10.0, 10.0)));
        assert!(!d.contains(Pt::new(10.0, 10.0)));
        assert_eq!(d.local(Pt::new(-1430.0, 20.0)), Pt::new(10.0, 20.0));
    }
}
