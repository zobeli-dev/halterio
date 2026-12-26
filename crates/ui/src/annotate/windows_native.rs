//! Windows: what Annotate's two pop-ups need from Win32 that GPUI doesn't
//! offer. After Scrawl's Windows port (MIT, `src/win/overlay.rs` and
//! `docs/windows.md` there).
//!
//! - Both stay on top, never activate, have no taskbar button, and are left
//!   out of every screen capture (`WDA_EXCLUDEFROMCAPTURE`), so the samples
//!   never show them. Windows 11's border, corners and shadow and GPUI's
//!   transparent-gradient accent (a faint veil) are turned off.
//! - The ink overlay is made layered and transparent in its build callback,
//!   before GPUI's first frame (made layered later, DirectComposition stops
//!   showing it): clicks fall through a window that is both.
//! - GPUI places windows in global points with the scale of the monitor it
//!   creates them on, which is wrong across monitors of different DPI, so
//!   both are placed in physical pixels here, a turn after they open: inside
//!   a GPUI update the `WM_SIZE` and `WM_DPICHANGED` a move sends can't reach
//!   GPUI, and the window would keep its old layout size and scale. They open
//!   hidden ([`super::popup_options`]) and are shown once placed. Placing is
//!   a foreground task, so the capsule's later resizes queue behind it.
//!
//! Nothing keeps GPUI alive here (Scrawl needs a hidden window for that):
//! Halterio's main window does, and Halterio quits with it as before.
use std::ffi::c_void;

use gpui::App;
use halterio_annotate::Display;
use halterio_annotate::platform::{display_pixels, exclude_from_capture};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, LWA_ALPHA,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};
use windows::core::{PCSTR, w};

/// A window kept to place it later: its `HWND`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Handle(isize);

fn hwnd(handle: &Handle) -> HWND {
    HWND(handle.0 as *mut c_void)
}

pub(super) fn handle(window: &gpui::Window) -> Option<Handle> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(Handle(handle.hwnd.get())),
        _ => None,
    }
}

/// The `HWND` as a number. Annotate's windows are left out of capture by
/// their own attribute, so the recorder's exclusion list goes unused here.
pub(super) fn window_number(window: &gpui::Window) -> Option<u32> {
    handle(window).map(|h| h.0 as usize as u32)
}

/// On top, never activated, no taskbar button, not captured, no chrome.
fn float(handle: Handle, extra: u32) {
    let hwnd = hwnd(&handle);
    // SAFETY: style changes on our own window.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let added = WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | extra;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style | added) as isize);
        if extra & WS_EX_LAYERED.0 != 0 {
            // Alpha 255 keeps GPUI's per-pixel alpha as it is.
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
    }
    strip_chrome(hwnd);
    exclude_from_capture(handle.0);
}

/// The ink overlay: clicks go through to the apps below.
pub(super) fn pass_through(window: &gpui::Window) {
    if let Some(handle) = handle(window) {
        float(handle, WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0);
    }
}

/// The capsule: clickable, but never takes the keys from the app in front.
pub(super) fn no_shadow(window: &gpui::Window) {
    if let Some(handle) = handle(window) {
        float(handle, 0);
    }
}

/// Covers `display` exactly, a turn later (see the module doc); the overlay
/// then draws from its top-left.
pub(super) fn cover_screen(window: &gpui::Window, display: Display, cx: &mut App) -> (f32, f32) {
    if let Some(handle) = handle(window) {
        cx.spawn(async move |_| {
            if let Some(rect) = display_pixels(&display, 0.0, 0.0, display.width, display.height) {
                place(handle, rect);
            }
        })
        .detach();
    }
    (0.0, 0.0)
}

/// Puts the capsule `top` points below the top of `display`, centred, a
/// turn later.
pub(super) fn show_top_center(
    window: &gpui::Window,
    display: Display,
    width: f32,
    height: f32,
    top: f32,
    cx: &mut App,
) {
    if let Some(handle) = handle(window) {
        cx.spawn(async move |_| {
            let x = (display.width - width) / 2.0;
            if let Some(rect) = display_pixels(&display, x, top, width, height) {
                place(handle, rect);
            }
        })
        .detach();
    }
}

/// Resizes the capsule to `width` x `height` points, centred on its monitor
/// and keeping its top. Call it outside any GPUI update.
pub(super) fn fit_top_center(handle: &Handle, width: f32, height: f32) {
    let hwnd = hwnd(handle);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut top = POINT::default();
    // SAFETY: plain queries on our own window.
    let (monitor, scale) = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(monitor, &mut info).as_bool()
            || !ClientToScreen(hwnd, &mut top).as_bool()
        {
            return;
        }
        (info.rcMonitor, GetDpiForWindow(hwnd).max(1) as f32 / 96.0)
    };
    let (w, h) = (
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    );
    let x = monitor.left + (monitor.right - monitor.left - w) / 2;
    place(handle.clone(), [x, top.y, w, h]);
}

/// Puts the window's client area (what GPUI draws) over `rect` (physical
/// pixels: left, top, width, height), on top, and shows it without
/// activating it. Outside GPUI updates only: the moves reach GPUI's resize
/// and DPI handlers at once.
fn place(handle: Handle, rect: [i32; 4]) {
    let hwnd = hwnd(&handle);
    let [x, y, w, h] = rect;
    // SAFETY: moves our own window.
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        // Measured where it is now: a move onto a monitor of another DPI has
        // GPUI resize it to Windows' suggested rect.
        let (mut window, mut client, mut origin) =
            (RECT::default(), RECT::default(), POINT::default());
        if GetWindowRect(hwnd, &mut window).is_ok()
            && GetClientRect(hwnd, &mut client).is_ok()
            && ClientToScreen(hwnd, &mut origin).as_bool()
        {
            let [x, y, w, h] = grown_by_frame(rect, window, origin, client);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        }
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

/// The window rect whose client area is `target`, given the window's rect,
/// its client area's screen origin and its client rect now.
fn grown_by_frame(target: [i32; 4], window: RECT, origin: POINT, client: RECT) -> [i32; 4] {
    let [x, y, w, h] = target;
    let (left, top) = (origin.x - window.left, origin.y - window.top);
    let right = window.right - origin.x - client.right;
    let bottom = window.bottom - origin.y - client.bottom;
    [x - left, y - top, w + left + right, h + top + bottom]
}

/// Turns off Windows 11's rounded corners, border and shadow around a
/// transparent pop-up (a ghost box), and GPUI's transparent-gradient accent.
fn strip_chrome(hwnd: HWND) {
    let round = DWMWCP_DONOTROUND;
    let policy = DWMNCRP_DISABLED;
    let none = 0xFFFF_FFFE_u32; // DWMWA_COLOR_NONE
    // SAFETY: documented attributes with 4-byte values.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            4,
        );
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const none).cast(), 4);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            (&raw const policy).cast(),
            4,
        );
    }
    disable_accent(hwnd);
}

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    gradient: u32,
    animation_id: u32,
}

#[repr(C)]
struct CompositionData {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}

type SetWindowCompositionAttribute = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;

/// `SetWindowCompositionAttribute(WCA_ACCENT_POLICY, ACCENT_DISABLED)`, which
/// user32 exports without a header (GPUI sets the accent the same way).
fn disable_accent(hwnd: HWND) {
    // SAFETY: the export's documented-by-use signature, as GPUI calls it.
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
            return;
        };
        let Some(proc) = GetProcAddress(
            user32,
            PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
        ) else {
            return;
        };
        let set: SetWindowCompositionAttribute = std::mem::transmute(proc);
        let mut policy = AccentPolicy {
            state: 0,
            flags: 0,
            gradient: 0,
            animation_id: 0,
        };
        let mut data = CompositionData {
            attribute: 19,
            data: (&raw mut policy).cast(),
            size: std::mem::size_of::<AccentPolicy>(),
        };
        set(hwnd, &mut data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_grown_by_its_frame() {
        // A 1-pixel resize frame all round, the client area at (101, 51).
        let window = RECT {
            left: 100,
            top: 50,
            right: 402,
            bottom: 252,
        };
        let client = RECT {
            left: 0,
            top: 0,
            right: 300,
            bottom: 200,
        };
        let origin = POINT { x: 101, y: 51 };
        assert_eq!(
            grown_by_frame([0, 0, 1920, 1080], window, origin, client),
            [-1, -1, 1922, 1082]
        );
        // No frame: placed as asked.
        let bare = RECT {
            left: 101,
            top: 51,
            right: 401,
            bottom: 251,
        };
        assert_eq!(
            grown_by_frame([10, 20, 30, 40], bare, origin, client),
            [10, 20, 30, 40]
        );
    }
}
