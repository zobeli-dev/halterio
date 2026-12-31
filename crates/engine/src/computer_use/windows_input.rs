//! Mouse and keyboard input for one window while it stays in the background.
//!
//! Nothing here goes through the system input queue the way `SendInput` does,
//! so the user's pointer, keyboard focus and foreground window stay theirs.
//!
//! - **Posted messages** reach classic controls, Windows Forms and Chromium
//!   (browsers, Electron), covered windows included. Apps ask Windows, not the
//!   message, whether Ctrl, Shift or a mouse button is down (`GetKeyState`).
//!   That table belongs to the input queue of the app's thread, so [`Held`]
//!   joins the queue for the moment of the input and marks the keys there. The
//!   real keyboard, and every other app, is unaffected.
//! - **WPF** takes posted keys but no pointer messages, and **XAML** (WinUI,
//!   Store apps) takes neither. Their controls have UI Automation actions.
//!
//! Injected touch would reach WPF, but it is no background input: Windows
//! turns it into mouse input as well, which takes the user's pointer along.
//!
//! The one case where the user could notice is an agent working in the very
//! window the user is typing in: the two share a queue. [`wait_for_quiet`]
//! waits for a pause, and gives up without sending anything if there is none.

use std::ptr::null_mut;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure};
use windows_sys::Win32::Foundation::{GetLastError, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::HiDpi::{
    GetWindowDpiAwarenessContext, PhysicalToLogicalPointForPerMonitorDPI,
    SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardState, GetLastInputInfo, LASTINPUTINFO, MAPVK_VK_TO_VSC, MapVirtualKeyW, SetFocus,
    SetKeyboardState,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT, ChildWindowFromPointEx, GA_ROOT,
    GUITHREADINFO, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongPtrW, GetWindowThreadProcessId, HTCLIENT, HTTRANSPARENT, IsHungAppWindow,
    RealChildWindowFromPoint, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetWindowLongPtrW, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_NULL, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WS_EX_NOACTIVATE,
};

use super::action::{Key, Modifier, MouseButton};
use super::apps::Foreground;
use super::windows::virtual_key;
use super::windows_apps::{class_name, post, thread_focus};
use super::windows_lift::{Lifted, Rank, on_top_at};

/// The user has to have been quiet this long before input goes to the window
/// they are in.
const QUIET: Duration = Duration::from_millis(500);
/// How long to wait for that pause.
const QUIET_WAIT: Duration = Duration::from_secs(4);
/// One turn of the app's message loop.
const TURN: Duration = Duration::from_millis(15);
const DRAG_STEPS: i32 = 12;
const NESTING: usize = 32;

const VK_LBUTTON: usize = 0x01;
const VK_RBUTTON: usize = 0x02;
const VK_MBUTTON: usize = 0x04;
const VK_ESCAPE: usize = 0x1B;
const MK_SHIFT: usize = 0x04;
const MK_CONTROL: usize = 0x08;
const BS_GROUPBOX: isize = 0x7;
const BS_TYPEMASK: isize = 0xF;

/// What posted input a window takes in the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    Posted,
    /// Keys, but no pointer.
    Keys,
    /// Only through its UI Automation actions.
    None,
}

/// What `class` (a window's class name) accepts.
pub(super) fn delivery(class: &str) -> Delivery {
    const XAML: &[&str] = &[
        "ApplicationFrameWindow",
        "Windows.UI.",
        "Microsoft.UI.",
        "WinUIDesktopWin32WindowClass",
    ];
    if class.starts_with("HwndWrapper[") {
        Delivery::Keys
    } else if XAML.iter().any(|prefix| class.starts_with(prefix)) {
        Delivery::None
    } else {
        Delivery::Posted
    }
}

fn thread_of(window: HWND) -> u32 {
    // SAFETY: a plain window query.
    unsafe { GetWindowThreadProcessId(window, null_mut()) }
}

/// Hold back while the user is busy in `window` itself.
pub(super) fn wait_for_quiet(window: HWND) -> anyhow::Result<()> {
    // SAFETY: a plain window query.
    let front = unsafe { GetForegroundWindow() };
    if front.is_null() || thread_of(front) != thread_of(window) {
        return Ok(());
    }
    let started = Instant::now();
    loop {
        let mut last = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `last` is sized for the call.
        let idle = unsafe {
            if GetLastInputInfo(&mut last) == 0 {
                return Ok(());
            }
            GetTickCount().wrapping_sub(last.dwTime)
        };
        if Duration::from_millis(idle.into()) >= QUIET {
            return Ok(());
        }
        ensure!(
            started.elapsed() < QUIET_WAIT,
            "the user is working in this window right now, so nothing was sent. Do something \
             else first, or wait a little and try again"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Keys and buttons marked as down in the input queue of `window`'s thread,
/// and nowhere else, until dropped. The queues stay joined that long: the
/// system forgets the marks once they part.
struct Held {
    ours: u32,
    theirs: u32,
    before: [u8; 256],
}

impl Held {
    fn hold(window: HWND, keys: &[usize]) -> anyhow::Result<Self> {
        wait_for_quiet(window)?;
        // SAFETY: plain queries; the state buffers are the 256 bytes the
        // calls use, and `drop` undoes the attachment.
        unsafe {
            // Joining the queue of a thread that never reads it would leave
            // this one waiting with it.
            ensure!(
                IsHungAppWindow(window) == 0,
                "the app is not responding; nothing was sent"
            );
            let (ours, theirs) = (GetCurrentThreadId(), thread_of(window));
            if AttachThreadInput(ours, theirs, 1) == 0 {
                bail!(
                    "Windows does not let Halterio send this app input (error {}); it may be \
                     running as administrator",
                    GetLastError()
                );
            }
            let mut held = Held {
                ours,
                theirs,
                before: [0; 256],
            };
            GetKeyboardState(held.before.as_mut_ptr());
            // What the user happens to hold is not part of this input.
            for key in [0x01, 0x02, 0x04, 0x10, 0x11, 0x12, 0x5B, 0x5C]
                .into_iter()
                .chain(0xA0..=0xA5)
            {
                held.before[key] &= 0x7F;
            }
            held.set(keys);
            Ok(held)
        }
    }

    fn set(&self, keys: &[usize]) {
        let mut state = self.before;
        for key in keys {
            state[*key] |= 0x80;
        }
        // SAFETY: a full 256-byte table.
        unsafe { SetKeyboardState(state.as_ptr()) };
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: restores the table read in `hold` and leaves the queue.
        unsafe {
            SetKeyboardState(self.before.as_ptr());
            AttachThreadInput(self.ours, self.theirs, 0);
        }
    }
}

/// The virtual keys for `modifiers`: the general key and the left one, since
/// apps ask for either.
fn modifier_keys(modifiers: &[Modifier]) -> Vec<usize> {
    modifiers
        .iter()
        .flat_map(|modifier| match modifier {
            Modifier::Ctrl => vec![0x11, 0xA2],
            Modifier::Shift => vec![0x10, 0xA0],
            Modifier::Alt => vec![0x12, 0xA4],
            Modifier::Win => vec![0x5B],
        })
        .collect()
}

/// Let the app's thread go round its message loop a few times, so that it has
/// read what was posted.
fn settle(window: HWND) {
    for _ in 0..4 {
        std::thread::sleep(TURN);
        let mut answer = 0;
        // SAFETY: an empty message with a deadline.
        unsafe { SendMessageTimeoutW(window, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 500, &mut answer) };
    }
}

fn packed(x: i32, y: i32) -> isize {
    (((y as u16 as u32) << 16) | x as u16 as u32) as i32 as isize
}

/// A point in the window that gets the message, in the pixels it counts in.
struct Spot {
    window: HWND,
    client: POINT,
    screen: POINT,
}

/// Runs `f` with this thread seeing coordinates as `window` does: a window
/// the system scales up counts in unscaled pixels.
pub(super) fn as_window<T>(window: HWND, f: impl FnOnce() -> T) -> T {
    // SAFETY: changes this thread's awareness only, and puts it back.
    unsafe {
        let before = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(window));
        let result = f();
        if !before.is_null() {
            SetThreadDpiAwarenessContext(before);
        }
        result
    }
}

/// Post a message with a point in it, in the pixels `window` counts in.
/// Windows rescales the point when the sender counts differently.
fn post_at(window: HWND, message: u32, wparam: usize, point: isize) -> anyhow::Result<()> {
    as_window(window, || post(window, message, wparam, point))
}

/// The innermost control of `root` at a point in physical screen pixels.
fn spot(root: HWND, at: POINT) -> anyhow::Result<Spot> {
    let mut screen = at;
    // SAFETY: converts one point for a live window.
    unsafe { PhysicalToLogicalPointForPerMonitorDPI(root, &mut screen) };
    let found = as_window(root, || {
        let mut window = root;
        let mut client = screen;
        for _ in 0..NESTING {
            client = screen;
            // SAFETY: plain window queries.
            let child = unsafe {
                ScreenToClient(window, &mut client);
                let child = ChildWindowFromPointEx(
                    window,
                    client,
                    CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT,
                );
                // A group box covers the controls drawn inside it.
                if !child.is_null()
                    && class_name(child).eq_ignore_ascii_case("button")
                    && GetWindowLongPtrW(child, GWL_STYLE) & BS_TYPEMASK == BS_GROUPBOX
                {
                    RealChildWindowFromPoint(window, client)
                } else {
                    child
                }
            };
            if child.is_null() || child == window {
                break;
            }
            window = child;
        }
        Spot {
            window,
            client,
            screen,
        }
    });
    let mut hit = 0usize;
    // Asked from the window's own view of the screen: the system converts the
    // point when the two differ.
    // SAFETY: a query with a deadline.
    let answered = as_window(found.window, || unsafe {
        SendMessageTimeoutW(
            found.window,
            WM_NCHITTEST,
            0,
            packed(found.screen.x, found.screen.y),
            SMTO_ABORTIFHUNG,
            500,
            &mut hit,
        )
    });
    let hit = hit as i32;
    if answered != 0 && hit != HTCLIENT as i32 && hit != HTTRANSPARENT {
        return Err(Foreground(
            "that point is on the window's frame or a scroll bar; use scroll, or the element's \
             own action"
                .into(),
        )
        .into());
    }
    Ok(found)
}

fn refuse(class: &str) -> anyhow::Error {
    Foreground(format!(
        "this app ({class}) takes pointer input only from the real mouse, and that spot has no \
         UI Automation action"
    ))
    .into()
}

/// Windows Forms checks that nothing lies over a click.
fn reach(root: HWND, points: &[POINT]) -> anyhow::Result<Option<Lifted>> {
    if !class_name(root).starts_with("WindowsForms10.") {
        return Ok(None);
    }
    let lifted = Lifted::to_reach(root, points)?;
    if points.iter().any(|at| on_top_at(*at) != root) {
        return Err(Foreground(
            "this app drops clicks where another window covers it, and one does".into(),
        )
        .into());
    }
    Ok(lifted)
}

/// Click at `at` (physical screen pixels) in `root`.
pub(super) fn click(
    root: HWND,
    at: POINT,
    button: MouseButton,
    clicks: u8,
    modifiers: &[Modifier],
) -> anyhow::Result<()> {
    let spot = spot(root, at)?;
    let class = class_name(spot.window);
    if delivery(&class) != Delivery::Posted {
        return Err(refuse(&class));
    }
    let (down, up, again, key, mask) = match button {
        MouseButton::Left => (
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
            WM_LBUTTONDBLCLK,
            VK_LBUTTON,
            1,
        ),
        MouseButton::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP, WM_RBUTTONDOWN, VK_RBUTTON, 2),
        MouseButton::Middle => (
            WM_MBUTTONDOWN,
            WM_MBUTTONUP,
            WM_MBUTTONDOWN,
            VK_MBUTTON,
            0x10,
        ),
    };
    let mut wparam = 0;
    if modifiers.contains(&Modifier::Ctrl) {
        wparam |= MK_CONTROL;
    }
    if modifiers.contains(&Modifier::Shift) {
        wparam |= MK_SHIFT;
    }
    let point = packed(spot.client.x, spot.client.y);
    let keys = modifier_keys(modifiers);
    let _lifted = reach(root, &[at])?;
    let held = Held::hold(spot.window, &keys)?;
    post_at(spot.window, WM_MOUSEMOVE, wparam, point)?;
    settle(spot.window);
    for n in 0..clicks {
        let mut pressed = keys.clone();
        pressed.push(key);
        held.set(&pressed);
        let message = if n == 0 { down } else { again };
        post_at(spot.window, message, wparam | mask, point)?;
        std::thread::sleep(TURN);
        // Some controls start a modal loop on the press, which ends when it
        // sees the button go up.
        let released = post_at(spot.window, up, wparam, point);
        settle(spot.window);
        held.set(&keys);
        released?;
    }
    settle(spot.window);
    Ok(())
}

/// Press at `from`, move to `to` and release, all inside `root`.
pub(super) fn drag(root: HWND, from: POINT, to: POINT) -> anyhow::Result<()> {
    let spot = spot(root, from)?;
    let class = class_name(spot.window);
    if delivery(&class) != Delivery::Posted {
        return Err(refuse(&class));
    }
    let end = as_window(root, || {
        let mut end = to;
        // SAFETY: point conversions for a live window.
        unsafe {
            PhysicalToLogicalPointForPerMonitorDPI(root, &mut end);
            ScreenToClient(spot.window, &mut end);
        }
        end
    });
    let start = spot.client;
    let _lifted = reach(root, &[from, to])?;
    let held = Held::hold(spot.window, &[])?;
    post_at(spot.window, WM_MOUSEMOVE, 0, packed(start.x, start.y))?;
    settle(spot.window);
    held.set(&[VK_LBUTTON]);
    post_at(spot.window, WM_LBUTTONDOWN, 1, packed(start.x, start.y))?;
    let mut carrying = false;
    for step in 1..=DRAG_STEPS {
        std::thread::sleep(TURN);
        if let Some(carrier) = carrying_window(spot.window) {
            // The app started a system drag-and-drop, which follows the real
            // pointer and would drop on whatever is under it. Call it off.
            let _ = post(carrier, WM_KEYDOWN, VK_ESCAPE, 1);
            let _ = post(carrier, WM_KEYUP, VK_ESCAPE, 1);
            carrying = true;
            settle(spot.window);
            break;
        }
        let x = start.x + (end.x - start.x) * step / DRAG_STEPS;
        let y = start.y + (end.y - start.y) * step / DRAG_STEPS;
        post_at(spot.window, WM_MOUSEMOVE, 1, packed(x, y))?;
    }
    settle(spot.window);
    let last = if carrying { start } else { end };
    let released = post_at(spot.window, WM_LBUTTONUP, 0, packed(last.x, last.y));
    settle(spot.window);
    drop(held);
    released?;
    if carrying {
        return Err(Foreground(
            "dragging this starts a system drag-and-drop, which follows the real pointer. It was \
             cancelled and nothing was dropped. Use cut and paste, or a menu or button that moves it"
                .into(),
        )
        .into());
    }
    Ok(())
}

/// The window OLE captures the mouse with while a drag-and-drop runs on
/// `window`'s thread.
fn carrying_window(window: HWND) -> Option<HWND> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is sized for the call.
    let read = unsafe { GetGUIThreadInfo(thread_of(window), &mut info) } != 0;
    (read && !info.hwndCapture.is_null() && class_name(info.hwndCapture) == "CLIPBRDWNDCLASS")
        .then_some(info.hwndCapture)
}

/// Turn the wheel at `at`: positive `vertical` is away from the user (up),
/// positive `horizontal` is right, in notches.
pub(super) fn wheel(root: HWND, at: POINT, vertical: i32, horizontal: i32) -> anyhow::Result<()> {
    let spot = spot(root, at)?;
    let class = class_name(spot.window);
    if delivery(&class) != Delivery::Posted {
        return Err(refuse(&class));
    }
    let point = packed(spot.screen.x, spot.screen.y);
    let _held = Held::hold(spot.window, &[])?;
    for (message, notches) in [(WM_MOUSEWHEEL, vertical), (WM_MOUSEHWHEEL, horizontal)] {
        for _ in 0..notches.abs() {
            let delta = (120 * notches.signum()) as i16 as u16 as usize;
            post_at(spot.window, message, delta << 16, point)?;
            std::thread::sleep(TURN);
        }
    }
    settle(spot.window);
    Ok(())
}

/// For a thread that has joined the queue of `window`. The focus raises the
/// window, so it goes right back down.
fn take_focus(window: HWND) {
    // SAFETY: plain window calls.
    unsafe {
        let rank = Rank::of(GetAncestor(window, GA_ROOT));
        SetFocus(window);
        rank.restore();
    }
}

/// Give `window` the focus within its app's own queue. The user's stays where
/// it is.
pub(super) fn focus(window: HWND) -> anyhow::Result<()> {
    let _held = Held::hold(window, &[])?;
    take_focus(window);
    settle(window);
    Ok(())
}

/// Press `key` in `window` (the one with the app's own keyboard focus) while
/// `modifiers` are down.
pub(super) fn chord(window: HWND, modifiers: &[Modifier], key: Key) -> anyhow::Result<()> {
    let (vk, extended) = virtual_key(key)?;
    // SAFETY: layout lookup.
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as isize;
    // Alt, on its own, makes it a system key.
    let system = modifiers.contains(&Modifier::Alt) && !modifiers.contains(&Modifier::Ctrl);
    let mut base = 1 | (scan << 16);
    if extended {
        base |= 1 << 24;
    }
    if system {
        base |= 1 << 29;
    }
    let (down, up) = if system {
        (WM_SYSKEYDOWN, WM_SYSKEYUP)
    } else {
        (WM_KEYDOWN, WM_KEYUP)
    };
    let _held = Held::hold(window, &modifier_keys(modifiers))?;
    // WPF drops keys while it has no focus.
    if delivery(&class_name(window)) == Delivery::Keys && thread_focus(window).is_none() {
        take_focus(window);
        settle(window);
    }
    post(window, down, vk as usize, base)?;
    post(window, up, vk as usize, base | (1 << 30) | (1 << 31))?;
    settle(window);
    Ok(())
}

/// Keeps a window from coming to the front while it gets input: an app that
/// was never in front may take that place the first time one of its controls
/// is focused.
pub(super) struct Inactive {
    root: HWND,
    added: bool,
}

/// The windows [`Inactive`] holds back right now.
static HELD_BACK: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Whether `window` carries the no-activation style only because of us.
pub(super) fn held_back(window: HWND) -> bool {
    HELD_BACK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&(window as usize))
}

impl Inactive {
    pub(super) fn keep(root: HWND) -> Self {
        // SAFETY: reads and sets a style bit, removed again on drop. Setting
        // it waits for the window, so not while it hangs; and a window that is
        // in front already stays as the user has it.
        unsafe {
            let style = GetWindowLongPtrW(root, GWL_EXSTYLE);
            let added = style & WS_EX_NOACTIVATE as isize == 0
                && IsHungAppWindow(root) == 0
                && GetForegroundWindow() != root;
            if added {
                HELD_BACK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(root as usize);
                SetWindowLongPtrW(root, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as isize);
            }
            Inactive { root, added }
        }
    }
}

impl Drop for Inactive {
    fn drop(&mut self) {
        if self.added {
            // SAFETY: removes only the bit `keep` added.
            unsafe {
                let style = GetWindowLongPtrW(self.root, GWL_EXSTYLE);
                SetWindowLongPtrW(self.root, GWL_EXSTYLE, style & !(WS_EX_NOACTIVATE as isize));
            }
            HELD_BACK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|window| *window != self.root as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_toolkit_gets_the_input_it_takes() {
        for class in [
            "Chrome_WidgetWin_1",
            "WindowsForms10.Window.8.app.0.1",
            "Edit",
            "Qt5152QWindowIcon",
        ] {
            assert_eq!(delivery(class), Delivery::Posted, "{class}");
        }
        assert_eq!(
            delivery("HwndWrapper[App.exe;;0c1f]"),
            Delivery::Keys,
            "WPF"
        );
        for class in [
            "ApplicationFrameWindow",
            "Windows.UI.Core.CoreWindow",
            "Microsoft.UI.Content.DesktopChildSiteBridge",
        ] {
            assert_eq!(delivery(class), Delivery::None, "{class}");
        }
    }

    #[test]
    fn points_pack_like_makelparam() {
        assert_eq!(packed(3, 5), 0x0005_0003);
        // Monitors left of or above the main one have negative coordinates.
        assert_eq!(packed(-1, 2) as u32, 0x0002_FFFF);
        assert_eq!(packed(-2, -1) as u32, 0xFFFF_FFFE);
    }

    #[test]
    fn modifiers_are_held_as_the_general_and_the_left_key() {
        assert_eq!(
            modifier_keys(&[Modifier::Ctrl, Modifier::Shift]),
            [0x11, 0xA2, 0x10, 0xA0]
        );
        assert!(modifier_keys(&[]).is_empty());
    }
}
