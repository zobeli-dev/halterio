//! Windows geometry, kept pure so it's tested on every OS.
//!
//! Halterio is per-monitor DPI aware (GPUI's manifest; the recorder's threads
//! ask for it too), so Windows reports the pointer and monitors in physical
//! pixels, and each monitor has its own scale. Annotate works in points (what
//! GPUI lays out in, and what ink widths are measured in), and with mixed
//! scales there's no single global point space: a 150% monitor right of a
//! 100% one would overlap it if both were divided by their scale.
//!
//! So on Windows a display's `origin` is its top-left in physical pixels and
//! its size is in its own points, and the pointer is placed the same way: its
//! monitor's pixel origin plus its distance from there in that monitor's
//! points. Points on one display are exactly its points; displays never
//! overlap (a monitor's points fit inside its pixels, scales being at least
//! 100%), so the display under the pointer is never ambiguous.
use crate::{Display, Pt};

/// Windows' 100% DPI.
pub const BASE_DPI: u32 = 96;

/// A monitor as Windows reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monitor {
    /// Its `HMONITOR`, which is also GPUI's display id on Windows.
    pub id: u32,
    /// Left, top, right, bottom, in physical pixels.
    pub rect: [i32; 4],
    /// Its effective DPI (96 at 100%).
    pub dpi: u32,
    pub primary: bool,
}

impl Monitor {
    /// Pixels per point.
    pub fn scale(&self) -> f32 {
        if self.dpi == 0 {
            1.0
        } else {
            self.dpi as f32 / BASE_DPI as f32
        }
    }

    pub fn width(&self) -> i32 {
        self.rect[2] - self.rect[0]
    }

    pub fn height(&self) -> i32 {
        self.rect[3] - self.rect[1]
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.rect[0] && y >= self.rect[1] && x < self.rect[2] && y < self.rect[3]
    }

    /// Annotate's display for it: pixel origin, size in points.
    pub fn display(&self) -> Display {
        let scale = self.scale();
        Display {
            id: self.id,
            origin: Pt::new(self.rect[0] as f32, self.rect[1] as f32),
            width: self.width() as f32 / scale,
            height: self.height() as f32 / scale,
            scale,
        }
    }

    /// A pixel on this monitor as a global point (see the module doc).
    pub fn point(&self, x: i32, y: i32) -> Pt {
        let scale = self.scale();
        Pt::new(
            self.rect[0] as f32 + (x - self.rect[0]) as f32 / scale,
            self.rect[1] as f32 + (y - self.rect[1]) as f32 / scale,
        )
    }

    /// A rectangle given in this monitor's points from its top-left, in
    /// physical pixels: left, top, width, height.
    pub fn pixels(&self, x: f32, y: f32, width: f32, height: f32) -> [i32; 4] {
        let scale = self.scale();
        [
            self.rect[0] + (x * scale).round() as i32,
            self.rect[1] + (y * scale).round() as i32,
            (width * scale).round() as i32,
            (height * scale).round() as i32,
        ]
    }
}

/// The primary monitor first, so it's the fallback when the pointer is off
/// every display.
pub fn ordered(mut monitors: Vec<Monitor>) -> Vec<Monitor> {
    monitors.sort_by_key(|m| (!m.primary, m.rect[0], m.rect[1]));
    monitors
}

/// A capture of `width` x `height` pixels no longer than `long_edge` on its
/// long side; never upscaled.
pub fn fit(width: u32, height: u32, long_edge: u32) -> (u32, u32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let fit = (long_edge as f32 / w.max(h)).min(1.0);
    (
        ((w * fit).round() as u32).max(1),
        ((h * fit).round() as u32).max(1),
    )
}

/// Tightly packed BGRA (what GDI hands back) as opaque RGBA, in place.
pub fn bgra_to_rgba(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
}

/// Windows 10 version 2004 (build 19041) brought `WDA_EXCLUDEFROMCAPTURE`,
/// which keeps the ink overlay and the capsule out of the screenshots.
pub const EXCLUDE_FROM_CAPTURE_BUILD: u32 = 19041;

#[cfg(test)]
mod tests {
    use super::*;

    /// The monitor holding the pixel, else the nearest one.
    fn monitor_at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
        monitors.iter().find(|m| m.contains(x, y)).or_else(|| {
            monitors.iter().min_by_key(|m| {
                let dx = (m.rect[0] - x).max(x - (m.rect[2] - 1)).max(0) as i64;
                let dy = (m.rect[1] - y).max(y - (m.rect[3] - 1)).max(0) as i64;
                dx * dx + dy * dy
            })
        })
    }

    /// A 100% 1920x1080 primary with a 150% 2880x1800 laptop to its right.
    fn mixed() -> Vec<Monitor> {
        vec![
            Monitor {
                id: 0x2002,
                rect: [1920, 0, 4800, 1800],
                dpi: 144,
                primary: false,
            },
            Monitor {
                id: 0x1001,
                rect: [0, 0, 1920, 1080],
                dpi: 96,
                primary: true,
            },
        ]
    }

    #[test]
    fn displays_take_their_monitors_points() {
        let laptop = mixed()[0].display();
        assert_eq!(laptop.origin, Pt::new(1920.0, 0.0));
        assert_eq!(
            (laptop.width, laptop.height, laptop.scale),
            (1920.0, 1200.0, 1.5)
        );
        let left = Monitor {
            id: 3,
            rect: [-2560, 0, 0, 1440],
            dpi: 192,
            primary: false,
        };
        let d = left.display();
        assert_eq!(d.origin, Pt::new(-2560.0, 0.0));
        assert_eq!((d.width, d.height, d.scale), (1280.0, 720.0, 2.0));
        assert_eq!(Monitor { dpi: 0, ..left }.scale(), 1.0);
    }

    #[test]
    fn the_pointer_lands_in_its_monitors_points_and_on_one_display_only() {
        let monitors = ordered(mixed());
        let displays: Vec<Display> = monitors.iter().map(Monitor::display).collect();
        // Dividing pixels by the scale would put this laptop pixel at
        // 1480 points, inside the primary as well.
        let at = monitor_at(&monitors, 2220, 150).unwrap().point(2220, 150);
        assert_eq!(at, Pt::new(2120.0, 100.0));
        let holding: Vec<u32> = displays
            .iter()
            .filter(|d| d.contains(at))
            .map(|d| d.id)
            .collect();
        assert_eq!(holding, [0x2002]);
        let laptop = displays.iter().find(|d| d.id == 0x2002).unwrap();
        assert_eq!(laptop.local(at), Pt::new(200.0, 100.0));
        // A primary pixel stays put, and is only on the primary.
        let at = monitor_at(&monitors, 1500, 500).unwrap().point(1500, 500);
        assert_eq!(at, Pt::new(1500.0, 500.0));
        assert_eq!(displays.iter().filter(|d| d.contains(at)).count(), 1);
        // The far corner of every monitor stays on it.
        for m in &monitors {
            let corner = m.point(m.rect[2] - 1, m.rect[3] - 1);
            let d = m.display();
            assert!(d.contains(corner), "{m:?} {corner:?}");
            assert_eq!(displays.iter().filter(|d| d.contains(corner)).count(), 1);
        }
    }

    #[test]
    fn monitors_are_found_or_the_nearest_is() {
        let monitors = ordered(mixed());
        assert!(monitors[0].primary);
        assert_eq!(monitor_at(&monitors, 10, 10).unwrap().id, 0x1001);
        assert_eq!(monitor_at(&monitors, 1920, 10).unwrap().id, 0x2002);
        // Below the primary, which is shorter than the laptop.
        assert_eq!(monitor_at(&monitors, 100, 1500).unwrap().id, 0x1001);
        assert_eq!(monitor_at(&monitors, 9000, 10).unwrap().id, 0x2002);
        assert!(monitor_at(&[], 0, 0).is_none());
    }

    #[test]
    fn points_on_a_monitor_become_its_pixels() {
        let laptop = mixed()[0];
        assert_eq!(
            laptop.pixels(0.0, 0.0, 1920.0, 1200.0),
            [1920, 0, 2880, 1800]
        );
        // A 318x34 capsule centred 40 points from the top.
        assert_eq!(
            laptop.pixels((1920.0 - 318.0) / 2.0, 40.0, 318.0, 34.0),
            [1920 + 1202, 60, 477, 51]
        );
    }

    #[test]
    fn captures_fit_the_long_edge_and_never_upscale() {
        assert_eq!(fit(3840, 2160, 1920), (1920, 1080));
        assert_eq!(fit(2880, 1800, 1920), (1920, 1200));
        assert_eq!(fit(1366, 768, 1920), (1366, 768));
        assert_eq!(fit(0, 0, 1920), (1, 1));
    }

    #[test]
    fn bgra_becomes_opaque_rgba() {
        let mut px = [1, 2, 3, 0, 10, 20, 30, 7];
        bgra_to_rgba(&mut px);
        assert_eq!(px, [3, 2, 1, 255, 30, 20, 10, 255]);
    }
}
