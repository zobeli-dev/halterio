//! Linux: X11 read directly (`x11`), Wayland through the desktop's portals
//! (`wayland`).
//!
//! The session is Wayland when `WAYLAND_DISPLAY` is set, else X11 when
//! `DISPLAY` is, the way GPUI (and Hex) pick it: a Wayland session with
//! XWayland is never treated as X11.
//!
//! X11 gives everything Annotate needs: the pointer, its buttons and Shift
//! are polled (`QueryPointer`), the displays are RandR's monitors, and the
//! screen is read from the X server, with Annotate's own windows put back to
//! what's below them (see [`x11::Source`]). Wayland gives an app no global
//! pointer, keys or window list, so the pointer comes from Annotate's ink
//! overlay while it draws ([`feed_pointer`]), the displays from GPUI
//! ([`set_wayland_displays`]), and the screen from the screenshot portal,
//! which can't leave Annotate's windows out. Ported in spirit from Hex's
//! Linux capture (`crates/capture/src/linux`, MIT, Anomaly).
mod wayland;
mod x11;

use super::{Image, Input, Unavailable};
use crate::{Display, Pt};

/// The desktop session Annotate runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    X11,
    Wayland,
    None,
}

/// The session from the environment (see the module's docs).
pub fn session() -> Session {
    session_from(
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        std::env::var_os("DISPLAY").as_deref(),
    )
}

fn session_from(wayland: Option<&std::ffi::OsStr>, display: Option<&std::ffi::OsStr>) -> Session {
    let set = |value: Option<&std::ffi::OsStr>| value.is_some_and(|v| !v.is_empty());
    if set(wayland) {
        Session::Wayland
    } else if set(display) {
        Session::X11
    } else {
        Session::None
    }
}

pub fn availability() -> Result<(), Unavailable> {
    match session() {
        Session::X11 => x11::availability(),
        Session::Wayland => wayland::availability(),
        Session::None => Err(Unavailable::NoSession),
    }
}

/// Nothing to ask ahead of time: the portal asks itself, X11 never does.
pub fn request_screen_recording() {}

pub fn input() -> Input {
    match session() {
        Session::X11 => x11::input(),
        Session::Wayland => wayland::input(),
        Session::None => Input::default(),
    }
}

pub fn displays() -> Vec<Display> {
    match session() {
        Session::X11 => x11::displays(),
        Session::Wayland => wayland::displays(),
        Session::None => Vec::new(),
    }
}

/// Wayland: the displays as GPUI sees them (logical points, its ids), set
/// before a recording starts. Ignored on X11.
pub fn set_wayland_displays(displays: Vec<Display>) {
    wayland::set_displays(displays);
}

/// Wayland: where the pointer is over the ink overlay (global points), and
/// its primary button; `None` once it left. The overlay feeds it while it
/// takes the pointer, which is only while drawing. Ignored on X11.
pub fn feed_pointer(at: Option<Pt>, primary_down: bool) {
    wayland::feed_pointer(at, primary_down);
}

/// X11: pixels per point, as GPUI works it out (`GPUI_X11_SCALE_FACTOR`,
/// then `Xft.dpi`, then RandR). 1 elsewhere.
pub fn x11_scale() -> f32 {
    match session() {
        Session::X11 => x11::scale(),
        _ => 1.0,
    }
}

/// An X11 session with no compositing manager running, where a
/// transparent window's clear pixels show black and a shaped one's cut-away
/// parts don't always repaint.
pub fn x11_without_compositor() -> bool {
    session() == Session::X11
        && x11rb::connect(None).is_ok_and(|(conn, screen)| !x11::compositing_manager(&conn, screen))
}

/// Screenshots of one display.
pub struct ScreenSource(Source);

enum Source {
    X11(Box<x11::Source>),
    Wayland(wayland::Source),
    None,
}

impl ScreenSource {
    pub fn new(display: Display) -> Self {
        Self(match session() {
            Session::X11 => match x11::Source::new(display) {
                Ok(source) => Source::X11(Box::new(source)),
                Err(e) => {
                    tracing::warn!(error = %e, "Annotate couldn't open the X11 display");
                    Source::None
                }
            },
            Session::Wayland => Source::Wayland(wayland::Source::new(display)),
            Session::None => Source::None,
        })
    }

    /// The display as pixels no longer than `long_edge` on their long side,
    /// leaving out the windows in `exclude` (X11 window ids) where the
    /// session allows it.
    pub fn capture(&mut self, exclude: &[u32], long_edge: u32) -> anyhow::Result<Image> {
        let image = match &mut self.0 {
            Source::X11(source) => source.capture(exclude)?,
            Source::Wayland(source) => source.capture()?,
            Source::None => return Err(Unavailable::NoSession.into()),
        };
        Ok(fit(image, long_edge))
    }
}

/// `image` shrunk (by averaging) so its long side is at most `long_edge`;
/// never enlarged.
fn fit(image: Image, long_edge: u32) -> Image {
    let long = image.width.max(image.height);
    if long <= long_edge || long_edge == 0 {
        return image;
    }
    let ratio = long_edge as f64 / long as f64;
    let width = ((image.width as f64 * ratio).round() as u32).max(1);
    let height = ((image.height as f64 * ratio).round() as u32).max(1);
    let (sw, sh) = (image.width as usize, image.height as usize);
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height as usize {
        let y0 = y * sh / height as usize;
        let y1 = ((y + 1) * sh / height as usize).max(y0 + 1).min(sh);
        for x in 0..width as usize {
            let x0 = x * sw / width as usize;
            let x1 = ((x + 1) * sw / width as usize).max(x0 + 1).min(sw);
            let mut sum = [0u32; 3];
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let i = row + sx * 4;
                    sum[0] += u32::from(image.rgba[i]);
                    sum[1] += u32::from(image.rgba[i + 1]);
                    sum[2] += u32::from(image.rgba[i + 2]);
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (y * width as usize + x) * 4;
            rgba[o] = (sum[0] / n) as u8;
            rgba[o + 1] = (sum[1] / n) as u8;
            rgba[o + 2] = (sum[2] / n) as u8;
            rgba[o + 3] = 255;
        }
    }
    Image {
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn wayland_wins_over_xwayland_and_empty_values_count_as_unset() {
        let wl = Some(OsStr::new("wayland-1"));
        let x = Some(OsStr::new(":0"));
        let empty = Some(OsStr::new(""));
        assert_eq!(session_from(wl, x), Session::Wayland);
        assert_eq!(session_from(empty, x), Session::X11);
        assert_eq!(session_from(None, x), Session::X11);
        assert_eq!(session_from(None, empty), Session::None);
    }

    #[test]
    fn fitting_averages_down_and_never_upscales() {
        let mut rgba = Vec::new();
        for i in 0..16u8 {
            rgba.extend_from_slice(&[i * 10, 0, 0, 255]);
        }
        let image = Image {
            width: 4,
            height: 4,
            rgba,
        };
        let same = fit(image.clone(), 8);
        assert_eq!((same.width, same.height), (4, 4));
        let half = fit(image, 2);
        assert_eq!((half.width, half.height), (2, 2));
        // The top-left 2x2 block holds 0, 10, 40, 50.
        assert_eq!(half.rgba[0], 25);
        assert_eq!(half.rgba[3], 255);
    }
}
