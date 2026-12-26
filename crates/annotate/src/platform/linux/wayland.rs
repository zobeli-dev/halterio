//! Wayland: the screen from the desktop's screenshot portal, the pointer
//! and the displays handed in by the UI.
//!
//! Wayland gives an app no global pointer, no key state and no window list,
//! so Annotate can't poll them as it does on X11 and macOS: the ink overlay
//! takes the pointer while drawing and feeds it here ([`feed_pointer`]), and
//! Shift alone can't draw. The portal's screenshot is the whole desktop
//! with Annotate's windows in it (Wayland can't leave them out, as in Hex);
//! it's cut to the recorded display. Each screenshot's file is deleted once
//! read.
use std::io::Read as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{Context, Result, anyhow, ensure};
use ashpd::desktop::screenshot::{Screenshot, ScreenshotProxy};

use super::{Image, Input, Unavailable};
use crate::{Display, Pt};

/// A screenshot file larger than this isn't read.
const MAX_FILE: u64 = 256 << 20;

#[derive(Default)]
struct Fed {
    displays: Vec<Display>,
    pointer: Option<Pt>,
    primary_down: bool,
}

static FED: Mutex<Fed> = Mutex::new(Fed {
    displays: Vec::new(),
    pointer: None,
    primary_down: false,
});

fn fed() -> std::sync::MutexGuard<'static, Fed> {
    FED.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn set_displays(displays: Vec<Display>) {
    fed().displays = displays;
}

pub(super) fn feed_pointer(at: Option<Pt>, primary_down: bool) {
    let mut fed = fed();
    if let Some(at) = at {
        fed.pointer = Some(at);
    }
    fed.primary_down = at.is_some() && primary_down;
}

pub(super) fn displays() -> Vec<Display> {
    fed().displays.clone()
}

pub(super) fn input() -> Input {
    let fed = fed();
    Input {
        pointer: fed.pointer.unwrap_or_default(),
        primary_down: fed.primary_down,
        shift_alone: false,
    }
}

/// 0: not probed yet, 1: there, 2: missing, 3: probing.
static PORTAL: AtomicU8 = AtomicU8::new(0);

fn probe() -> bool {
    let there = futures::executor::block_on(async { ScreenshotProxy::new().await.is_ok() });
    PORTAL.store(if there { 1 } else { 2 }, Ordering::Release);
    there
}

/// Missing only once a probe found no portal; the first call starts the
/// probe and doesn't wait for it (Settings calls this while drawing).
pub(super) fn availability() -> Result<(), Unavailable> {
    match PORTAL.load(Ordering::Acquire) {
        2 => Err(Unavailable::ScreenshotPortal),
        0 if PORTAL
            .compare_exchange(0, 3, Ordering::AcqRel, Ordering::Acquire)
            .is_ok() =>
        {
            let _ = std::thread::Builder::new()
                .name("annotate-portal-probe".into())
                .spawn(probe);
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) struct Source {
    display: Display,
}

impl Source {
    pub(super) fn new(display: Display) -> Self {
        Self { display }
    }

    pub(super) fn capture(&mut self) -> Result<Image> {
        if PORTAL.load(Ordering::Acquire) != 1 && !probe() {
            return Err(Unavailable::ScreenshotPortal.into());
        }
        let path = futures::executor::block_on(async {
            let response = Screenshot::request()
                .interactive(false)
                .modal(false)
                .send()
                .await?
                .response()?;
            Ok::<_, ashpd::Error>(response.uri().as_str().to_owned())
        })
        .map_err(|e| anyhow!("the screenshot portal refused: {e}"))?;
        let path = url::Url::parse(&path)
            .context("the screenshot portal returned no file")?
            .to_file_path()
            .map_err(|_| anyhow!("the screenshot portal returned a non-file URI"))?;
        let read = read_png(&path);
        // The portal wrote it for this request alone.
        let _ = std::fs::remove_file(&path);
        let desktop = desktop_bounds(&displays()).unwrap_or(self.display);
        crop(read?, &desktop, &self.display)
    }
}

fn read_png(path: &std::path::Path) -> Result<Image> {
    let file = std::fs::File::open(path).context("couldn’t open the portal’s screenshot")?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "the portal’s screenshot is too large"
    );
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .context("screenshot too large")?
    ];
    let info = reader.next_frame(&mut buffer)?;
    let (width, height) = (info.width, info.height);
    let pixels = &buffer[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], 255])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => anyhow::bail!("the portal’s screenshot is paletted"),
    };
    Ok(Image {
        width,
        height,
        rgba,
    })
}

/// The box around every display, in global points.
fn desktop_bounds(displays: &[Display]) -> Option<Display> {
    let first = displays.first()?;
    let (mut x0, mut y0) = (first.origin.x, first.origin.y);
    let (mut x1, mut y1) = (x0 + first.width, y0 + first.height);
    for d in displays {
        x0 = x0.min(d.origin.x);
        y0 = y0.min(d.origin.y);
        x1 = x1.max(d.origin.x + d.width);
        y1 = y1.max(d.origin.y + d.height);
    }
    Some(Display {
        id: 0,
        origin: Pt::new(x0, y0),
        width: x1 - x0,
        height: y1 - y0,
        scale: 1.0,
    })
}

/// The part of a whole-desktop screenshot that shows `display`, in opaque
/// RGBA.
fn crop(image: Image, desktop: &Display, display: &Display) -> Result<Image> {
    let ratio = image.width as f32 / desktop.width.max(1.0);
    let x = (((display.origin.x - desktop.origin.x) * ratio).round() as u32).min(image.width);
    let y = (((display.origin.y - desktop.origin.y) * ratio).round() as u32).min(image.height);
    let width = ((display.width * ratio).round() as u32).min(image.width - x);
    let height = ((display.height * ratio).round() as u32).min(image.height - y);
    ensure!(
        width > 0 && height > 0,
        "the display isn’t in the screenshot"
    );
    if (x, y, width, height) == (0, 0, image.width, image.height) {
        let mut image = image;
        for px in image.rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        return Ok(image);
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in y..y + height {
        let start = ((row * image.width + x) * 4) as usize;
        rgba.extend_from_slice(&image.rgba[start..start + (width * 4) as usize]);
    }
    for px in rgba.chunks_exact_mut(4) {
        px[3] = 255;
    }
    Ok(Image {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f32, w: f32) -> Display {
        Display {
            id: 1,
            origin: Pt::new(x, 0.0),
            width: w,
            height: 100.0,
            scale: 1.0,
        }
    }

    #[test]
    fn a_two_display_screenshot_is_cut_to_the_recorded_one() {
        let left = display(0.0, 100.0);
        let right = display(100.0, 50.0);
        let desktop = desktop_bounds(&[left, right]).unwrap();
        assert_eq!((desktop.width, desktop.height), (150.0, 100.0));
        // Scaled 2x: 300x200 pixels, the right display red.
        let mut rgba = vec![0u8; 300 * 200 * 4];
        for y in 0..200 {
            for x in 200..300 {
                rgba[(y * 300 + x) * 4] = 255;
            }
        }
        let image = Image {
            width: 300,
            height: 200,
            rgba,
        };
        let cut = crop(image, &desktop, &right).unwrap();
        assert_eq!((cut.width, cut.height), (100, 200));
        assert!(cut.rgba.chunks_exact(4).all(|p| p == [255, 0, 0, 255]));
    }

    #[test]
    fn the_fed_pointer_is_dropped_when_it_leaves() {
        feed_pointer(Some(Pt::new(5.0, 6.0)), true);
        assert_eq!(input().pointer, Pt::new(5.0, 6.0));
        assert!(input().primary_down);
        feed_pointer(None, true);
        assert!(!input().primary_down);
        assert!(!input().shift_alone);
    }
}
