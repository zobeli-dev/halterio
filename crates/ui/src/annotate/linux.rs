//! Annotate's windows and commands on Linux.
//!
//! X11: the ink overlay and the capsule are override-redirect pop-ups that
//! never take focus. GPUI places them on its one X screen, so they're moved
//! onto the recorded RandR monitor here, and shaped with the SHAPE
//! extension: the overlay to its live strokes (an empty input shape lets
//! clicks through), the capsule to its pill. Shaping keeps them right
//! without a compositing manager (where a transparent window shows black),
//! and tells the screen source which pixels to put back
//! (`halterio_annotate::platform`).
//!
//! Wayland: both are layer-shell surfaces on the overlay layer (wlroots
//! compositors such as Sway and Hyprland; GNOME has no layer-shell, so they
//! can't show there). The overlay lets clicks through with an empty input
//! region, and takes the pointer while drawing, the only time Annotate sees
//! it on Wayland. Like Hex, Annotate's windows show in Wayland samples.
//!
//! Commands: `halterio annotate down|up|toggle` reach the running app over
//! a socket in its data folder, for desktops with no shortcuts portal.
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    App, AsyncApp, Bounds, Div, InteractiveElement, MouseButton, Pixels, Window, WindowBounds,
    WindowHandle, WindowKind, WindowOptions, point, px, size,
};
use halterio_annotate::ink::{self, LiveInk};
use halterio_annotate::platform::{self as core_platform, Session, session};
use halterio_annotate::{Display, Pt};
use x11rb::connection::Connection as _;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{ClipOrdering, ConfigureWindowAux, ConnectionExt as _, Rectangle};
use x11rb::rust_connection::RustConnection;

use super::hotkey::{self, Key};
use super::overlay::InkOverlay;

const SOCKET: &str = "annotate.sock";

fn x11() -> Option<&'static RustConnection> {
    static CONN: OnceLock<Option<RustConnection>> = OnceLock::new();
    CONN.get_or_init(|| x11rb::connect(None).ok().map(|(conn, _)| conn))
        .as_ref()
}

fn wayland() -> bool {
    #[cfg(feature = "annotate-fixture")]
    if FIXTURE_WAYLAND.load(Ordering::Acquire) {
        return true;
    }
    session() == Session::Wayland
}

#[cfg(feature = "annotate-fixture")]
static FIXTURE_WAYLAND: AtomicBool = AtomicBool::new(false);

/// The fixture as a Wayland desktop missing everything Annotate checks for
/// (`HALTERIO_ANNOTATE_WAYLAND`).
#[cfg(feature = "annotate-fixture")]
pub(super) fn fixture_wayland() {
    FIXTURE_WAYLAND.store(true, Ordering::Release);
    NO_LAYER_SHELL.store(true, Ordering::Release);
    hotkey::platform::fixture_missing();
}

/// The window's X11 id; none on Wayland.
pub(super) fn window_number(window: &Window) -> Option<u32> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        _ => None,
    }
}

/// Annotate's pop-up options for Linux: on Wayland a layer-shell surface on
/// the display, on X11 a pop-up at the display's place on the X screen.
pub(super) fn popup_options(
    display: Display,
    bounds: Bounds<Pixels>,
    mut options: WindowOptions,
) -> WindowOptions {
    if wayland() {
        let overlay = bounds.origin == point(px(0.0), px(0.0))
            && bounds.size == size(px(display.width), px(display.height));
        options.display_id = Some(gpui::DisplayId::new(u64::from(display.id)));
        options.kind = WindowKind::LayerShell(LayerShellOptions {
            namespace: if overlay {
                "halterio-annotate-ink"
            } else {
                "halterio-annotate"
            }
            .into(),
            layer: Layer::Overlay,
            anchor: if overlay {
                Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT
            } else {
                Anchor::TOP
            },
            // The whole output, panels included.
            exclusive_zone: overlay.then(|| px(-1.0)),
            margin: (!overlay).then(|| (bounds.origin.y, px(0.0), px(0.0), px(0.0))),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        });
    } else {
        // GPUI's X11 displays are X screens; the monitor is a place on it.
        options.display_id = None;
        options.window_bounds = Some(WindowBounds::Windowed(Bounds {
            origin: point(
                px(display.origin.x) + bounds.origin.x,
                px(display.origin.y) + bounds.origin.y,
            ),
            size: bounds.size,
        }));
    }
    options
}

/// The X11 window, its RandR monitor (by its top-left) and the scale.
fn placed(window: u32) -> Option<(&'static RustConnection, Display, f32)> {
    let conn = x11()?;
    let geometry = conn.get_geometry(window).ok()?.reply().ok()?;
    let scale = core_platform::x11_scale();
    let at = Pt::new(
        (f32::from(geometry.x) + 4.0) / scale,
        (f32::from(geometry.y) + 4.0) / scale,
    );
    let display = core_platform::display_at(at)?;
    Some((conn, display, scale))
}

/// The ink overlay's X11 window and the rectangles it's shaped to.
struct OverlayShape {
    window: u32,
    scale: f32,
    /// The rectangles last sent, as (x, y, width, height).
    sent: Vec<(i16, i16, u16, u16)>,
}

static OVERLAY: Mutex<Option<OverlayShape>> = Mutex::new(None);

/// Covers the overlay's display exactly, shaped to nothing yet (no ink) and
/// letting every click through. Its top-left is the display's.
pub(super) fn cover_screen(window: &Window, _display: Display, _cx: &mut App) -> (f32, f32) {
    let Some(id) = window_number(window) else {
        return (0.0, 0.0);
    };
    let Some((conn, display, scale)) = placed(id) else {
        return (0.0, 0.0);
    };
    let _ = conn.configure_window(
        id,
        &ConfigureWindowAux::new()
            .x((display.origin.x * scale).round() as i32)
            .y((display.origin.y * scale).round() as i32)
            .width((display.width * scale).round() as u32)
            .height((display.height * scale).round() as u32),
    );
    let _ = conn.shape_rectangles(SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, id, 0, 0, &[]);
    let _ = conn.flush();
    *OVERLAY.lock().unwrap_or_else(|e| e.into_inner()) = Some(OverlayShape {
        window: id,
        scale,
        sent: Vec::new(),
    });
    (0.0, 0.0)
}

/// Nothing more to place: X11 got its spot in [`popup_options`] and
/// [`no_shadow`], Wayland's compositor centres the layer surface.
pub(super) fn show_top_center(
    _window: &Window,
    _display: Display,
    _width: f32,
    _height: f32,
    _top: f32,
    _cx: &mut App,
) {
}

/// Clicks go through: an empty input shape (X11) or region (Wayland).
pub(super) fn pass_through(window: &Window) {
    if let Some(id) = window_number(window) {
        if let Some(conn) = x11() {
            let _ =
                conn.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, id, 0, 0, &[]);
            let _ = conn.flush();
        }
    } else {
        window.set_input_region(Some(&[]));
    }
}

/// X11: reshapes the overlay to the strokes still visible. Called every
/// frame while recording; talks to the X server only when they changed.
pub(super) fn shape_ink(ink: &LiveInk) {
    let mut overlay = OVERLAY.lock().unwrap_or_else(|e| e.into_inner());
    let Some(overlay) = overlay.as_mut() else {
        return;
    };
    let strokes = ink.visible(std::time::Instant::now());
    let rects = ink_rects(
        strokes.iter().map(|s| ink::smooth(&s.points)),
        overlay.scale,
    );
    let sent: Vec<_> = rects
        .iter()
        .map(|r| (r.x, r.y, r.width, r.height))
        .collect();
    if sent == overlay.sent {
        return;
    }
    if let Some(conn) = x11() {
        let _ = conn.shape_rectangles(
            SO::SET,
            SK::BOUNDING,
            ClipOrdering::UNSORTED,
            overlay.window,
            0,
            0,
            &rects,
        );
        let _ = conn.flush();
    }
    overlay.sent = sent;
}

/// The overlay closed: nothing left to shape.
pub(super) fn overlay_closed() {
    *OVERLAY.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Rectangles (window pixels) covering strokes (display points): one per
/// few points, padded past the pen's width.
fn ink_rects(strokes: impl Iterator<Item = Vec<Pt>>, scale: f32) -> Vec<Rectangle> {
    let pad = ink::WIDTH / 2.0 + 2.0;
    let mut rects = Vec::new();
    for points in strokes {
        let mut start = 0;
        while start < points.len() {
            // Overlapping by one point, so the segment between runs is covered.
            let run = &points[start..(start + 6).min(points.len())];
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for p in run {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            let left = ((x0 - pad) * scale).floor().max(0.0);
            let top = ((y0 - pad) * scale).floor().max(0.0);
            let right = ((x1 + pad) * scale).ceil();
            let bottom = ((y1 + pad) * scale).ceil();
            if right > left && bottom > top {
                rects.push(Rectangle {
                    x: left.min(i16::MAX as f32) as i16,
                    y: top.min(i16::MAX as f32) as i16,
                    width: (right - left).min(u16::MAX as f32) as u16,
                    height: (bottom - top).min(u16::MAX as f32) as u16,
                });
            }
            if start + 6 >= points.len() {
                break;
            }
            start += 5;
        }
    }
    rects
}

/// Row spans (pixels) of a `width` x `height` pill with round ends.
fn pill(width: u16, height: u16) -> Vec<Rectangle> {
    let r = f32::from(height) / 2.0;
    (0..height)
        .filter_map(|y| {
            let dy = f32::from(y) + 0.5 - r;
            let inset = (r - (r * r - dy * dy).max(0.0).sqrt()).round() as u16;
            let w = width.saturating_sub(inset * 2);
            (w > 0).then_some(Rectangle {
                x: inset as i16,
                y: y as i16,
                width: w,
                height: 1,
            })
        })
        .collect()
}

static SQUARE: AtomicBool = AtomicBool::new(false);

/// The capsule is drawn square and opaque: X11 with no compositing manager,
/// where its clear corners would show black and its shape's cut-away round
/// ends don't always repaint (seen on Xorg with openbox when a recording
/// stops). Decided as each capsule opens.
pub(crate) fn square_capsule() -> bool {
    SQUARE.load(Ordering::Acquire)
}

/// A window kept to move and resize later.
#[derive(Clone)]
pub(super) struct Handle {
    x11: Option<u32>,
    window: gpui::AnyWindowHandle,
}

pub(super) fn handle(window: &Window) -> Option<Handle> {
    Some(Handle {
        x11: window_number(window),
        window: window.window_handle(),
    })
}

/// The capsule: no shadow to drop; on X11 it's shaped to its pill and moved
/// to its spot (GPUI's placement is a little off).
pub(super) fn no_shadow(window: &Window) {
    SQUARE.store(
        window_number(window).is_some() && core_platform::x11_without_compositor(),
        Ordering::Release,
    );
    if let Some(handle) = handle(window) {
        let viewport = window.viewport_size();
        fit_top_center(&handle, viewport.width.into(), viewport.height.into());
    }
}

/// X11: the window `width` x `height` points, centred at the top of its
/// monitor where it is, shaped to a pill. Wayland does it in [`resize`].
pub(super) fn fit_top_center(handle: &Handle, width: f32, height: f32) {
    let Some(id) = handle.x11 else {
        return;
    };
    let Some((conn, display, scale)) = placed(id) else {
        return;
    };
    let w = (width * scale).round() as u16;
    let h = (height * scale).round() as u16;
    let x = ((display.origin.x + (display.width - width) / 2.0) * scale).round() as i32;
    let shape = if square_capsule() {
        vec![Rectangle {
            x: 0,
            y: 0,
            width: w,
            height: h,
        }]
    } else {
        pill(w, h)
    };
    // Shaped before it grows, so it never covers more than its shape.
    let _ = conn.shape_rectangles(
        SO::SET,
        SK::BOUNDING,
        ClipOrdering::YX_BANDED,
        id,
        0,
        0,
        &shape,
    );
    let _ = conn.configure_window(
        id,
        &ConfigureWindowAux::new()
            .x(x)
            .width(u32::from(w))
            .height(u32::from(h)),
    );
    let _ = conn.flush();
}

/// Wayland: the capsule's new size (the compositor keeps it centred at the
/// top). Nothing on X11.
pub(super) fn resize(handle: &Handle, width: f32, height: f32, cx: &mut AsyncApp) {
    if handle.x11.is_some() {
        return;
    }
    let _ = handle.window.update(cx, |_, window, _| {
        window.resize(size(px(width), px(height)))
    });
}

/// Wayland: the displays for this recording, from GPUI.
pub(super) fn refresh_displays(cx: &App) {
    if !wayland() {
        return;
    }
    let displays = cx
        .displays()
        .into_iter()
        .map(|d| {
            let bounds = d.bounds();
            Display {
                id: u64::from(d.id()) as u32,
                origin: Pt::new(bounds.origin.x.into(), bounds.origin.y.into()),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
                scale: 1.0,
            }
        })
        .collect();
    core_platform::set_wayland_displays(displays);
}

/// Wayland: while drawing, the overlay takes the pointer (all but a gap
/// around the capsule); otherwise clicks go through. Nothing on X11, where
/// the pointer is polled.
pub(super) fn drawing(overlay: Option<WindowHandle<InkOverlay>>, on: bool, cx: &mut App) {
    if !wayland() {
        return;
    }
    if !on {
        core_platform::feed_pointer(None, false);
    }
    let Some(overlay) = overlay else {
        return;
    };
    let _ = overlay.update(cx, |_, window, _| {
        if !on {
            window.set_input_region(Some(&[]));
            return;
        }
        let full = window.viewport_size();
        let (w, h) = (f32::from(full.width), f32::from(full.height));
        // The capsule: up to 380 wide, 34 tall, 40 from the top.
        let (gap_x, gap_w, gap_y, gap_h) = ((w - 400.0) / 2.0, 400.0, 34.0, 46.0);
        let rect = |x: f32, y: f32, rw: f32, rh: f32| Bounds {
            origin: point(px(x), px(y)),
            size: size(px(rw.max(0.0)), px(rh.max(0.0))),
        };
        window.set_input_region(Some(&[
            rect(0.0, 0.0, w, gap_y),
            rect(0.0, gap_y + gap_h, w, h - gap_y - gap_h),
            rect(0.0, gap_y, gap_x, gap_h),
            rect(gap_x + gap_w, gap_y, w - gap_x - gap_w, gap_h),
        ]));
    });
}

/// The overlay's root, feeding the pointer to the recorder while it has it
/// (Wayland, drawing). `origin` is the window's top-left in global points.
pub(super) fn take_pointer(root: Div, origin: Pt) -> Div {
    let at = move |position: gpui::Point<Pixels>| {
        Pt::new(
            origin.x + f32::from(position.x),
            origin.y + f32::from(position.y),
        )
    };
    root.on_mouse_move(move |e: &gpui::MouseMoveEvent, _, _| {
        core_platform::feed_pointer(
            Some(at(e.position)),
            e.pressed_button == Some(MouseButton::Left),
        );
    })
    .on_mouse_down(MouseButton::Left, move |e, _, _| {
        core_platform::feed_pointer(Some(at(e.position)), true);
    })
    .on_mouse_up(MouseButton::Left, move |e, _, _| {
        core_platform::feed_pointer(Some(at(e.position)), false);
    })
}

static NO_LAYER_SHELL: AtomicBool = AtomicBool::new(false);

/// The overlay couldn't open on Wayland: no layer-shell (GNOME).
pub(super) fn overlay_failed() {
    if wayland() {
        NO_LAYER_SHELL.store(true, Ordering::Release);
    }
}

/// The capsule offers Draw while recording: on Wayland, where Shift can't
/// draw and the shortcut's release may never come.
pub(crate) fn draw_button() -> bool {
    wayland()
}

/// Settings rows about what this desktop lacks: (title, text, a problem).
pub(crate) fn notes(shortcut: &str) -> Vec<(&'static str, String, bool)> {
    use hotkey::platform::{Status, release_missing, status};
    let mut notes = Vec::new();
    if !wayland() {
        return notes;
    }
    match status() {
        Status::NoPortal => notes.push((
            "Shortcut",
            format!(
                "Your desktop has no GlobalShortcuts portal (Sway has none, nor GNOME 46 and older), so {shortcut} can’t be registered. In its keyboard settings, bind “halterio annotate down” to a key’s press and “halterio annotate up” to its release (Sway: bindsym F9 exec halterio annotate down, and bindsym --release F9 exec halterio annotate up), or “halterio annotate toggle” to start and stop"
            ),
            true,
        )),
        Status::Refused => notes.push((
            "Shortcut",
            format!(
                "Your desktop didn’t bind {shortcut}. Allow it in its keyboard settings, or bind “halterio annotate toggle” to a key there"
            ),
            true,
        )),
        Status::Ready | Status::Checking => {}
    }
    if release_missing() {
        notes.push((
            "Hold to draw",
            "Your desktop doesn’t report when the shortcut is let go, so holding it can’t draw. Click Draw in the capsule while recording, or bind “halterio annotate down” and “halterio annotate up” to the key’s press and release".to_owned(),
            true,
        ));
    }
    if NO_LAYER_SHELL.load(Ordering::Acquire) {
        notes.push((
            "Ink and capsule",
            "Your desktop doesn’t let apps draw over the screen (no layer-shell, as on GNOME), so the ink and the capsule can’t show. Recordings still work".to_owned(),
            true,
        ));
    }
    notes.push((
        "Wayland",
        "The ink and the capsule show in the keyframes, and Shift can’t draw: Wayland doesn’t let apps leave their windows out of screenshots or read keys outside them. Hold the shortcut, or click Draw in the capsule".to_owned(),
        false,
    ));
    notes
}

/// Listens for `halterio annotate` commands. Once, at launch.
pub(super) fn serve(data_dir: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("annotate-commands".into())
        .spawn(move || {
            if std::fs::create_dir_all(&data_dir).is_err() {
                return;
            }
            let path = data_dir.join(SOCKET);
            // Only Annotate uses this socket: a stale one from an earlier run
            // is safe to replace.
            let _ = std::fs::remove_file(&path);
            let Ok(socket) = UnixDatagram::bind(&path) else {
                tracing::warn!("Annotate couldn't listen for commands");
                return;
            };
            let mut buffer = [0u8; 16];
            while let Ok(n) = socket.recv(&mut buffer) {
                match &buffer[..n] {
                    b"down" => hotkey::platform::inject(Key::Down),
                    b"up" => hotkey::platform::inject(Key::Up),
                    b"toggle" => {
                        hotkey::platform::inject(Key::Down);
                        hotkey::platform::inject(Key::Up);
                    }
                    _ => {}
                }
            }
        });
}

/// `halterio annotate <action>`: hands `down`, `up` or `toggle` to the
/// running app.
pub fn request_running(data_dir: &Path, action: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(action, "down" | "up" | "toggle"),
        "use down, up or toggle"
    );
    let socket = UnixDatagram::unbound()?;
    socket
        .connect(data_dir.join(SOCKET))
        .and_then(|_| socket.send(action.as_bytes()))
        .map(|_| ())
        .map_err(|_| {
            anyhow::anyhow!("Couldn’t reach Halterio. Make sure it’s open with Annotate on.")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_is_covered_by_padded_runs_that_overlap() {
        let line: Vec<Pt> = (0..11)
            .map(|i| Pt::new(10.0 + i as f32 * 10.0, 50.0))
            .collect();
        let rects = ink_rects(std::iter::once(line), 2.0);
        // Points 0–5 and 5–10.
        assert_eq!(rects.len(), 2);
        let pad = ((ink::WIDTH / 2.0 + 2.0) * 2.0).ceil() as i16;
        assert_eq!(rects[0].x, 20 - pad);
        assert_eq!(rects[1].x, 120 - pad);
        assert!(i32::from(rects[0].x) + i32::from(rects[0].width) > i32::from(rects[1].x));
        assert!(ink_rects(std::iter::empty(), 1.0).is_empty());
    }

    #[test]
    fn a_pill_is_inset_at_its_round_ends_only() {
        let rows = pill(100, 34);
        assert_eq!(rows.len(), 34);
        assert!(rows[0].x > 8 && rows[0].width < 84);
        assert_eq!((rows[17].x, rows[17].width), (0, 100));
        assert_eq!(rows[0].x, rows[33].x);
    }
}
