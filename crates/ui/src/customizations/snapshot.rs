//! A picture of what a customization draws, for an agent's
//! `customization_status` `{snapshot: true}`: the agent checks what its
//! customization looks like without asking the person. macOS for now: the
//! app captures its own window (no Screen Recording permission is needed for
//! a process's own windows), then keeps only the part this customization
//! drew in. The rest of the window (other sessions, Settings, a pairing
//! code) is never in the picture (security audit 2026-12-05, LO-6).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use gpui::{App, Bounds, IntoElement, Pixels, Styled as _, WindowId};

/// Where each customization's views were painted, by window: recorded as
/// they're laid out, cleared before a snapshot so only what's on screen
/// then counts.
static DRAWN: Mutex<Option<HashMap<String, Vec<(WindowId, Bounds<Pixels>)>>>> = Mutex::new(None);

/// An invisible element over a customization's view that records where it
/// was laid out.
pub(crate) fn probe(id: String) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            let window = window.window_handle().window_id();
            let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
            let rects = drawn.get_or_insert_with(HashMap::new).entry(id).or_default();
            if !rects.contains(&(window, bounds)) {
                rects.push((window, bounds));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Forget where things were drawn: the next frame records them again.
pub(super) fn forget_drawn() {
    DRAWN.lock().unwrap_or_else(PoisonError::into_inner).take();
}

/// The window `id` drew in, and each area it drew there.
fn drawn(id: &str) -> Option<(WindowId, Vec<Bounds<Pixels>>)> {
    let drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    let rects = drawn.as_ref()?.get(id)?;
    let (window, _) = *rects.first()?;
    let areas = rects
        .iter()
        .filter(|(w, _)| *w == window)
        .map(|(_, rect)| *rect)
        .collect();
    Some((window, areas))
}

/// Capture what customization `id` drew to
/// `{data_dir}/customizations/.snapshots/<ms>-<id>.png`.
pub(super) fn capture(data_dir: &Path, id: &str, cx: &mut App) -> Result<PathBuf, String> {
    let (window, areas) = drawn(id)
        .ok_or_else(|| format!("{id} doesn’t draw anything in the window right now"))?;
    let dir = data_dir
        .join(halterio_customize::DIR_NAME)
        .join(".snapshots");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Keep the last few only.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        let excess = files.len().saturating_sub(10);
        for old in files.into_iter().take(excess) {
            let _ = std::fs::remove_file(old);
        }
    }
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(40)
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    let path = dir.join(format!("{stamp}-{safe}.png"));
    platform::capture(&path, window, &areas, cx)?;
    Ok(path)
}

/// `area` (window points) in an image of the window `image_size` pixels at
/// `scale` pixels per point: `(x, y, width, height)`, inside the image.
pub(crate) fn crop(
    area: Bounds<Pixels>,
    scale: f32,
    image_size: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let to_px = |v: Pixels| (f32::from(v) * scale).round().max(0.0) as u32;
    let x = to_px(area.origin.x).min(image_size.0);
    let y = to_px(area.origin.y).min(image_size.1);
    let right = to_px(area.origin.x + area.size.width).min(image_size.0);
    let bottom = to_px(area.origin.y + area.size.height).min(image_size.1);
    (right > x && bottom > y).then(|| (x, y, right - x, bottom - y))
}

/// Only what lies in `areas` (window points) of `window` (`scale` pixels per
/// point), each area copied on its own onto a clear image the size of the
/// box around them: what lies between two areas (another session, a
/// pairing code) is never in the picture (review F1-4). `None` when no area
/// is inside the image.
pub(crate) fn mask(
    window: &image::RgbaImage,
    areas: &[Bounds<Pixels>],
    scale: f32,
) -> Option<image::RgbaImage> {
    let size = window.dimensions();
    let rects: Vec<_> = areas
        .iter()
        .filter_map(|area| crop(*area, scale, size))
        .collect();
    let left = rects.iter().map(|r| r.0).min()?;
    let top = rects.iter().map(|r| r.1).min()?;
    let right = rects.iter().map(|r| r.0 + r.2).max()?;
    let bottom = rects.iter().map(|r| r.1 + r.3).max()?;
    let mut out = image::RgbaImage::new(right - left, bottom - top);
    for (x, y, w, h) in rects {
        let piece = image::imageops::crop_imm(window, x, y, w, h).to_image();
        image::imageops::replace(&mut out, &piece, i64::from(x - left), i64::from(y - top));
    }
    Some(out)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::Path;

    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use core_graphics::window::{
        create_image, kCGWindowImageBoundsIgnoreFraming, kCGWindowListOptionIncludingWindow,
    };
    use gpui::App;

    fn window_number(window: &gpui::Window) -> Option<u32> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
        let number = view.window()?.windowNumber();
        u32::try_from(number).ok().filter(|n| *n > 0)
    }

    pub(super) fn capture(
        path: &Path,
        target: gpui::WindowId,
        areas: &[gpui::Bounds<gpui::Pixels>],
        cx: &mut App,
    ) -> Result<(), String> {
        let windows = cx.windows();
        let (number, scale) = windows
            .iter()
            .filter(|handle| handle.window_id() == target)
            .find_map(|handle| {
                handle
                    .update(cx, |_, window, _| {
                        window_number(window).map(|n| (n, window.scale_factor()))
                    })
                    .ok()
                    .flatten()
            })
            .ok_or("The window it drew in is gone")?;
        let null = CGRect::new(
            &CGPoint::new(f64::INFINITY, f64::INFINITY),
            &CGSize::new(0.0, 0.0),
        );
        let image = create_image(
            null,
            kCGWindowListOptionIncludingWindow,
            number,
            kCGWindowImageBoundsIgnoreFraming,
        )
        .ok_or("macOS didn't give a picture of the window")?;
        let (width, height, row) = (image.width(), image.height(), image.bytes_per_row());
        if image.bits_per_pixel() != 32 || width == 0 || height == 0 {
            return Err("The window's picture is in a format Halterio doesn't read".into());
        }
        let data = image.data();
        let bytes = data.bytes();
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let line = &bytes[y * row..y * row + width * 4];
            for px in line.as_chunks::<4>().0 {
                // BGRA, premultiplied; the window is opaque enough to read.
                rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        let buffer = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
            .ok_or("The window's picture is malformed")?;
        super::mask(&buffer, areas, scale)
            .ok_or("It draws outside the window right now")?
            .save(path)
            .map_err(|e| e.to_string())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::Path;

    use gpui::App;

    pub(super) fn capture(
        _: &Path,
        _: gpui::WindowId,
        _: &[gpui::Bounds<gpui::Pixels>],
        _: &mut App,
    ) -> Result<(), String> {
        Err("A picture of the window is macOS-only for now".into())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn the_crop_is_the_drawn_area_in_pixels_inside_the_image() {
        let area = Bounds::new(point(px(10.0), px(20.0)), size(px(100.0), px(30.0)));
        assert_eq!(crop(area, 2.0, (2000, 1000)), Some((20, 40, 200, 60)));
        // Clipped to the image; nothing left is no picture.
        assert_eq!(crop(area, 2.0, (100, 1000)), Some((20, 40, 80, 60)));
        assert_eq!(crop(area, 2.0, (10, 10)), None);
    }

    /// F1-4: two views far apart (a sidebar row and the composer) show only
    /// themselves; the window between them stays out of the picture.
    #[test]
    fn far_apart_views_show_only_themselves() {
        let window = image::RgbaImage::from_pixel(400, 300, image::Rgba([9, 9, 9, 255]));
        let row = Bounds::new(point(px(0.0), px(0.0)), size(px(20.0), px(10.0)));
        let composer = Bounds::new(point(px(150.0), px(100.0)), size(px(40.0), px(20.0)));
        let picture = mask(&window, &[row, composer], 2.0).unwrap();
        // The box around both, in pixels.
        assert_eq!(picture.dimensions(), (380, 240));
        // Inside each view: the window's pixels.
        assert_eq!(picture.get_pixel(5, 5).0, [9, 9, 9, 255]);
        assert_eq!(picture.get_pixel(300 + 5, 200 + 5).0, [9, 9, 9, 255]);
        // Between them (the transcript, other sessions): clear.
        assert_eq!(picture.get_pixel(150, 100).0, [0, 0, 0, 0]);
        assert_eq!(picture.get_pixel(41, 21).0, [0, 0, 0, 0]);
        let painted = picture.pixels().filter(|px| px.0[3] != 0).count();
        assert_eq!(painted, 40 * 20 + 80 * 40, "only the two views' pixels");
        assert!(mask(&window, &[], 2.0).is_none());
    }
}
