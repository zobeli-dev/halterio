//! Lifting a covered window for the moment an action takes.
//!
//! Some apps look at what is on screen: Windows Forms drops a click when
//! another window lies over the spot, and Chromium stops drawing a page nobody can see, along with its scroll events
//! and animations. So a covered window goes above the others for that moment,
//! too transparent to be seen and without the focus, then back to its place.
//!
//! The user may be working right there, so the lifted window stays out of
//! reach of their pointer: Chromium's lets input through, and of a Forms
//! window, which has to be hit, only a dot around each point goes up.

use std::time::{Duration, Instant};

use anyhow::ensure;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, GetWindowRgn, RGN_ERROR, RGN_OR, SetWindowRgn,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::HiDpi::PhysicalToLogicalPointForPerMonitorDPI;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GW_ENABLEDPOPUP, GW_HWNDPREV, GWL_EXSTYLE, GetAncestor, GetCursorPos,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST,
    IsHungAppWindow, IsWindow, IsWindowVisible, LWA_ALPHA, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSENDCHANGING, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WindowFromPoint,
};

use super::windows::DpiScope;
use super::windows_apps::window_rect;
use super::windows_input::as_window;

/// The least that still counts as being there; zero lets input through.
const UNSEEN: u8 = 1;
/// Half the side of the dot that goes up around a point, in the window's own
/// pixels. On the screen it is up to `SCALE` times as large.
const DOT: i32 = 3;
const SCALE: i32 = 4;
/// The user's pointer has to rest this long before a dot goes up under it.
const REST: Duration = Duration::from_millis(300);
const REST_WAIT: Duration = Duration::from_secs(4);
/// Chromium notices within this that its window can be seen.
const NOTICED: Duration = Duration::from_millis(250);

/// The top-level window at a point in physical screen pixels.
pub(super) fn on_top_at(at: POINT) -> HWND {
    let _dpi = DpiScope::enter();
    // SAFETY: plain window queries.
    unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) }
}

fn covered(window: HWND) -> bool {
    let _dpi = DpiScope::enter();
    window_rect(window).is_some_and(|rect| {
        !(0..64).any(|i| {
            on_top_at(POINT {
                x: rect.left + (rect.right - rect.left) * (2 * (i % 8) + 1) / 16,
                y: rect.top + (rect.bottom - rect.top) * (2 * (i / 8) + 1) / 16,
            }) == window
        })
    })
}

/// A window above the others until dropped.
pub(super) struct Lifted {
    window: HWND,
    /// The one it was right under.
    above: HWND,
    added: isize,
    /// Whether it is cut down to dots.
    cut: bool,
}

fn can_lift(window: HWND) -> bool {
    // SAFETY: plain window queries.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        // A window with a transparency of its own keeps it, and a dialog of
        // its own would come along and be seen.
        let popup = GetWindow(window, GW_ENABLEDPOPUP);
        let has_dialog = !popup.is_null() && popup != window && IsWindowVisible(popup) != 0;
        style & (WS_EX_LAYERED | WS_EX_TOPMOST) == 0 && !has_dialog && IsHungAppWindow(window) == 0
    }
}

impl Lifted {
    /// So that `window` is what lies at `points`. Nothing to do when it
    /// already is.
    pub(super) fn to_reach(window: HWND, points: &[POINT]) -> anyhow::Result<Option<Self>> {
        if points.iter().all(|at| on_top_at(*at) == window) {
            return Ok(None);
        }
        wait_for_rest(points)?;
        Ok(Self::lift(window, WS_EX_LAYERED, points))
    }

    /// So that a fully covered `window` counts as visible to its app. Input
    /// passes through it.
    pub(super) fn to_be_drawn(window: HWND) -> Option<Self> {
        if !covered(window) {
            return None;
        }
        let lifted = Self::lift(window, WS_EX_LAYERED | WS_EX_TRANSPARENT, &[])?;
        std::thread::sleep(NOTICED);
        Some(lifted)
    }

    /// `dots`: where to leave something of the window; empty for all of it.
    fn lift(window: HWND, styles: u32, dots: &[POINT]) -> Option<Self> {
        if !can_lift(window) || (!dots.is_empty() && shaped(window)) {
            return None;
        }
        // SAFETY: window calls on another app's window that does not hang;
        // `drop` undoes them in reverse order. The system owns the region it
        // is given.
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            let mut lifted = Lifted {
                window,
                above: GetWindow(window, GW_HWNDPREV),
                added: styles as isize & !style,
                cut: false,
            };
            SetWindowLongPtrW(window, GWL_EXSTYLE, style | lifted.added);
            // Never up there while it can be seen.
            if SetLayeredWindowAttributes(window, 0, UNSEEN, LWA_ALPHA) == 0 {
                return None;
            }
            if !dots.is_empty() {
                // Its shape counts in the pixels the app knows.
                let rect = as_window(window, || window_rect(window))?;
                let region = CreateRectRgn(0, 0, 0, 0);
                for at in dots {
                    let mut own = *at;
                    PhysicalToLogicalPointForPerMonitorDPI(window, &mut own);
                    let (x, y) = (own.x - rect.left, own.y - rect.top);
                    let dot = CreateRectRgn(x - DOT, y - DOT, x + DOT + 1, y + DOT + 1);
                    CombineRgn(region, region, dot, RGN_OR);
                    DeleteObject(dot);
                }
                if SetWindowRgn(window, region, 0) == 0 {
                    DeleteObject(region);
                    return None;
                }
                lifted.cut = true;
            }
            place(window, HWND_TOPMOST);
            Some(lifted)
        }
    }
}

/// Whether the app gave its window a shape of its own.
fn shaped(window: HWND) -> bool {
    // SAFETY: a region made and deleted here.
    unsafe {
        let probe = CreateRectRgn(0, 0, 0, 0);
        let shaped = GetWindowRgn(window, probe) != RGN_ERROR;
        DeleteObject(probe);
        shaped
    }
}

fn place(window: HWND, after: HWND) {
    // SAFETY: a plain window call.
    unsafe {
        SetWindowPos(
            window,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
        );
    }
}

impl Drop for Lifted {
    fn drop(&mut self) {
        // SAFETY: plain window calls; removes only the styles `lift` added.
        unsafe {
            place(self.window, HWND_NOTOPMOST);
            // Unless the user has just gone to it, back under its neighbor.
            // Under an always-on-top one, it is where it was already.
            let topmost = |w: HWND| GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            if GetForegroundWindow() != self.window
                && !self.above.is_null()
                && IsWindow(self.above) != 0
                && !topmost(self.above)
            {
                place(self.window, self.above);
            }
            if self.cut {
                SetWindowRgn(self.window, std::ptr::null_mut(), 1);
            }
            if self.added != 0 {
                let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
                SetWindowLongPtrW(self.window, GWL_EXSTYLE, style & !self.added);
            }
        }
    }
}

/// A click of the user's must not land in a dot: wait until their pointer
/// rests, if it is over one.
fn wait_for_rest(points: &[POINT]) -> anyhow::Result<()> {
    let _dpi = DpiScope::enter();
    let started = Instant::now();
    loop {
        let mut at = POINT::default();
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: plain queries into sized structures.
        let (idle, pressed) = unsafe {
            GetCursorPos(&mut at);
            GetLastInputInfo(&mut last);
            (
                GetTickCount().wrapping_sub(last.dwTime),
                [1, 2, 4].iter().any(|button| GetAsyncKeyState(*button) < 0),
            )
        };
        let over = points
            .iter()
            .any(|p| (p.x - at.x).abs().max((p.y - at.y).abs()) <= DOT * SCALE);
        if !over || (!pressed && Duration::from_millis(idle.into()) >= REST) {
            return Ok(());
        }
        ensure!(
            started.elapsed() < REST_WAIT,
            "the user is using the pointer over this spot, so nothing was sent. Wait a little and \
             try again"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
