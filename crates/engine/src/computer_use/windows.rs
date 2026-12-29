//! Windows: GDI capture of the primary display and `SendInput` injection.
//!
//! Every call runs under a per-monitor-v2 DPI context for its thread, so
//! display metrics, captured pixels and cursor positions are all physical
//! pixels whatever the process manifest declares. The primary display's
//! top-left is the origin of the virtual screen, which is what
//! [`ScreenRect`] assumes.
//!
//! The app receiving input is the owner of the top-level window under the
//! point, or of the foreground window for typing and keys; Store apps are
//! named by the app inside their frame window, not `ApplicationFrameHost`.
//! Windows has no session-wide secure input, so a focused password field
//! (UI Automation's `IsPassword`) stands in for it.

use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::OnceLock;

use anyhow::{Context, anyhow, bail, ensure};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2,
};
use windows::core::Interface;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowThreadProcessId, SM_CXSCREEN, SM_CYSCREEN, SetCursorPos, WindowFromPoint,
};

use super::action::{InputEvent, Key, Modifier, MouseButton, NamedKey};
use super::geometry::{ScreenPoint, ScreenRect, normalized_absolute};
use super::protected::TargetApp;
use super::{Desktop, Rgba};

/// One notch of a mouse wheel.
const WHEEL_DELTA: i32 = 120;
/// How long UI Automation waits for a busy app, in milliseconds: to connect,
/// and for one call (a whole tree walk is one call).
const UIA_CONNECTION_TIMEOUT_MS: u32 = 2_000;
const UIA_TRANSACTION_TIMEOUT_MS: u32 = 4_000;

pub struct WindowsDesktop;

/// Physical-pixel metrics for this thread while alive.
pub(super) struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    pub(super) fn enter() -> Self {
        // SAFETY: changes only the calling thread's awareness; restored on drop.
        DpiScope(unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: restores the context returned by `enter`.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

fn primary() -> anyhow::Result<ScreenRect> {
    // SAFETY: plain metric queries.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ensure!(width > 0 && height > 0, "no primary display");
    Ok(ScreenRect {
        x: 0,
        y: 0,
        width: width as u32,
        height: height as u32,
    })
}

/// GDI handles released in reverse order of acquisition.
pub(super) struct Gdi {
    pub(super) screen: HDC,
    pub(super) memory: HDC,
    pub(super) bitmap: HBITMAP,
}

impl Gdi {
    /// The bitmap's `width` x `height` top-down pixels as RGBA. The bitmap
    /// must not be selected into a DC.
    pub(super) fn pixels(&self, width: i32, height: i32) -> anyhow::Result<Rgba> {
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: top-down rows.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: the buffer holds `height` rows of 32-bit pixels.
        let rows = unsafe {
            GetDIBits(
                self.memory,
                self.bitmap,
                0,
                height as u32,
                data.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        ensure!(rows == height, "reading the captured pixels failed");
        for pixel in data.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Rgba::new(width as u32, height as u32, data).context("capture")
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: each handle was created by this capture and is not selected
        // into a DC any more (the capture restores the original bitmap).
        unsafe {
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.screen.is_null() {
                ReleaseDC(null_mut(), self.screen);
            }
        }
    }
}

fn send_inputs(inputs: &[INPUT]) -> anyhow::Result<()> {
    // SAFETY: `inputs` is a valid slice of initialized INPUT structures.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        bail!(
            "Windows blocked the input. A window running as administrator, or a secure \
             desktop such as a UAC prompt or the lock screen, may be in front."
        );
    }
    Ok(())
}

fn mouse(dx: i32, dy: i32, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(vk: VIRTUAL_KEY, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Virtual key and whether it is an extended key (needs `KEYEVENTF_EXTENDEDKEY`).
pub(super) fn virtual_key(key: Key) -> anyhow::Result<(VIRTUAL_KEY, bool)> {
    Ok(match key {
        Key::Modifier(Modifier::Ctrl) => (0x11, false),
        Key::Modifier(Modifier::Shift) => (0x10, false),
        Key::Modifier(Modifier::Alt) => (0x12, false),
        Key::Modifier(Modifier::Win) => (0x5B, true),
        Key::Named(named) => match named {
            NamedKey::Enter => (0x0D, false),
            NamedKey::Tab => (0x09, false),
            NamedKey::Escape => (0x1B, false),
            NamedKey::Backspace => (0x08, false),
            NamedKey::Space => (0x20, false),
            NamedKey::CapsLock => (0x14, false),
            NamedKey::PageUp => (0x21, true),
            NamedKey::PageDown => (0x22, true),
            NamedKey::End => (0x23, true),
            NamedKey::Home => (0x24, true),
            NamedKey::Left => (0x25, true),
            NamedKey::Up => (0x26, true),
            NamedKey::Right => (0x27, true),
            NamedKey::Down => (0x28, true),
            NamedKey::PrintScreen => (0x2C, true),
            NamedKey::Insert => (0x2D, true),
            NamedKey::Delete => (0x2E, true),
            NamedKey::ContextMenu => (0x5D, true),
            NamedKey::F(n) => (0x70 + n as u16 - 1, false),
        },
        Key::Char(c) if c.is_ascii_alphanumeric() => (c.to_ascii_uppercase() as u16, false),
        Key::Char(c) => {
            let mut units = [0u16; 2];
            let encoded = c.encode_utf16(&mut units);
            ensure!(
                encoded.len() == 1,
                "`{c}` has no key on this keyboard layout"
            );
            // SAFETY: layout lookup for one UTF-16 unit.
            let scanned = unsafe { VkKeyScanW(encoded[0]) };
            ensure!(scanned != -1, "`{c}` has no key on this keyboard layout");
            ((scanned as u16) & 0xFF, false)
        }
    })
}

/// `s` as a NUL-terminated UTF-16 string.
pub(super) fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// The UI Automation client, created once for the process.
pub(super) struct Automation(IUIAutomation);

// SAFETY: the client is created in the multithreaded apartment, which
// `automation` keeps alive for the life of the process. Its objects are
// free-threaded there, so any thread that has not entered a single-threaded
// apartment (the engine's threads never do) may call and release them.
unsafe impl Send for Automation {}
unsafe impl Sync for Automation {}

impl std::ops::Deref for Automation {
    type Target = IUIAutomation;

    fn deref(&self) -> &IUIAutomation {
        &self.0
    }
}

/// The process's UI Automation client.
pub(super) fn automation() -> anyhow::Result<&'static Automation> {
    static AUTOMATION: OnceLock<Result<Automation, String>> = OnceLock::new();
    AUTOMATION
        .get_or_init(|| {
            // A parked thread holds the multithreaded apartment open, so every
            // thread that never initialized COM is in it implicitly.
            let (entered, apartment) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("computer-use-com".into())
                .spawn(move || {
                    // SAFETY: enters the MTA; the thread never leaves it.
                    let ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                    let _ = entered.send(ok);
                    loop {
                        std::thread::park();
                    }
                })
                .map_err(|e| format!("cannot start the COM thread: {e}"))?;
            if !apartment.recv().unwrap_or(false) {
                return Err("COM could not be initialized".into());
            }
            // SAFETY: plain COM activation; CUIAutomation8 needs Windows 8.
            let client: IUIAutomation = unsafe {
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
            }
            .map_err(|e| format!("UI Automation is unavailable: {e}"))?;
            if let Ok(timeouts) = client.cast::<IUIAutomation2>() {
                // SAFETY: setters on a live client.
                unsafe {
                    let _ = timeouts.SetConnectionTimeout(UIA_CONNECTION_TIMEOUT_MS);
                    let _ = timeouts.SetTransactionTimeout(UIA_TRANSACTION_TIMEOUT_MS);
                    // By default a pattern call focuses its element first,
                    // which can bring the app to the front.
                    let _ = timeouts.SetAutoSetFocus(false);
                }
            }
            Ok(Automation(client))
        })
        .as_ref()
        .map_err(|e| anyhow!("{e}"))
}

/// The full path of `pid`'s executable.
pub(super) fn executable(pid: u32) -> Option<PathBuf> {
    // SAFETY: a query-only handle, closed before returning; the buffer and
    // its length describe each other.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 32_768];
        let mut len = buffer.len() as u32;
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..len as usize])))
    }
}

/// The `FileDescription` of an executable's version resource: "Notepad",
/// "Google Chrome".
pub(super) fn file_description(path: &Path) -> Option<String> {
    let path = wide(path);
    // SAFETY: the version block is sized by GetFileVersionInfoSizeW, and
    // VerQueryValueW returns pointers into it with their lengths.
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |key: &str| -> Option<(*const c_void, u32)> {
            let key = wide(key);
            let mut value: *mut c_void = null_mut();
            let mut len = 0u32;
            (VerQueryValueW(block.as_ptr().cast(), key.as_ptr(), &mut value, &mut len) != 0
                && !value.is_null()
                && len > 0)
                .then_some((value as *const c_void, len))
        };
        // The first language and code page the file lists, else US English.
        let (language, codepage) = match query("\\VarFileInfo\\Translation") {
            Some((pair, len)) if len >= 4 => {
                let pair = pair as *const u16;
                (*pair, *pair.add(1))
            }
            _ => (0x0409, 0x04B0),
        };
        let (text, len) = query(&format!(
            "\\StringFileInfo\\{language:04x}{codepage:04x}\\FileDescription"
        ))?;
        let text =
            String::from_utf16_lossy(std::slice::from_raw_parts(text as *const u16, len as usize));
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

/// The app a process belongs to: named by its version resource, identified
/// by its executable's file name.
pub(super) fn app_for_pid(pid: u32) -> TargetApp {
    static OWN_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    let own_dir = OWN_DIR.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    });
    let path = executable(pid);
    let file_name = path
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let name = path
        .as_deref()
        .and_then(file_description)
        .or_else(|| {
            path.as_deref()
                .and_then(Path::file_stem)
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| format!("process {pid}"));
    let own = pid == std::process::id()
        || (own_dir.is_some() && path.as_deref().and_then(Path::parent) == own_dir.as_deref())
        || file_name.as_deref().is_some_and(halterio_executable);
    TargetApp {
        name,
        id: file_name,
        own,
    }
}

/// `halterio.exe`, `halterio-engine.exe`, an installer's `halterio-….exe`.
pub(super) fn halterio_executable(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    name == "halterio.exe" || (name.starts_with("halterio-") && name.ends_with(".exe"))
}

/// The process behind a top-level window. A Store app's window belongs to
/// `ApplicationFrameHost`; the app is the process of the window it hosts.
pub(super) fn window_pid(hwnd: HWND) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: writes the owning process id.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid == 0 {
        return None;
    }
    let frame_host = executable(pid)
        .as_deref()
        .and_then(Path::file_name)
        .is_some_and(|name| name.eq_ignore_ascii_case("ApplicationFrameHost.exe"));
    if !frame_host {
        return Some(pid);
    }
    struct Search {
        host: u32,
        hosted: u32,
    }
    unsafe extern "system" fn visit(child: HWND, state: LPARAM) -> i32 {
        // SAFETY: `state` is the `Search` below, alive for the enumeration.
        let search = unsafe { &mut *(state as *mut Search) };
        let mut pid = 0u32;
        // SAFETY: writes the owning process id.
        unsafe { GetWindowThreadProcessId(child, &mut pid) };
        if pid != 0 && pid != search.host {
            search.hosted = pid;
            return 0;
        }
        1
    }
    let mut search = Search {
        host: pid,
        hosted: 0,
    };
    // SAFETY: the callback only touches `search`, which outlives the call.
    unsafe { EnumChildWindows(hwnd, Some(visit), &mut search as *mut Search as LPARAM) };
    Some(if search.hosted != 0 {
        search.hosted
    } else {
        pid
    })
}

/// The focused element is a password field.
fn focused_password() -> anyhow::Result<bool> {
    let automation = automation()?;
    // SAFETY: UI Automation calls on a live client.
    unsafe {
        Ok(automation
            .GetFocusedElement()?
            .CurrentIsPassword()?
            .as_bool())
    }
}

impl Desktop for WindowsDesktop {
    fn target(&self, at: Option<ScreenPoint>) -> Option<TargetApp> {
        let _dpi = DpiScope::enter();
        // SAFETY: window queries with no out-pointers kept.
        let window = unsafe {
            match at {
                Some(p) => WindowFromPoint(POINT { x: p.x, y: p.y }),
                None => GetForegroundWindow(),
            }
        };
        if window.is_null() {
            return None;
        }
        // SAFETY: as above.
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        let root = if root.is_null() { window } else { root };
        Some(app_for_pid(window_pid(root)?))
    }

    fn secure_input(&self) -> bool {
        focused_password().unwrap_or(false)
    }

    fn display(&self) -> anyhow::Result<ScreenRect> {
        let _dpi = DpiScope::enter();
        primary()
    }

    fn capture(&self, region: ScreenRect) -> anyhow::Result<Rgba> {
        let _dpi = DpiScope::enter();
        let (width, height) = (region.width as i32, region.height as i32);
        ensure!(width > 0 && height > 0, "empty capture region");
        // SAFETY: standard GDI screen copy; every handle is owned by `gdi`
        // and the buffer is sized for `height` top-down rows of 32-bit pixels.
        unsafe {
            let mut gdi = Gdi {
                screen: GetDC(null_mut()),
                memory: null_mut(),
                bitmap: null_mut(),
            };
            ensure!(
                !gdi.screen.is_null(),
                "cannot open the screen device context"
            );
            gdi.memory = CreateCompatibleDC(gdi.screen);
            ensure!(
                !gdi.memory.is_null(),
                "cannot create a memory device context"
            );
            gdi.bitmap = CreateCompatibleBitmap(gdi.screen, width, height);
            ensure!(!gdi.bitmap.is_null(), "cannot allocate the capture bitmap");
            let original = SelectObject(gdi.memory, gdi.bitmap);
            let copied = BitBlt(
                gdi.memory,
                0,
                0,
                width,
                height,
                gdi.screen,
                region.x,
                region.y,
                SRCCOPY | CAPTUREBLT,
            );
            SelectObject(gdi.memory, original);
            ensure!(
                copied != 0,
                "the screen could not be captured (is the session locked or on a secure desktop?)"
            );
            gdi.pixels(width, height)
        }
    }

    fn send(&self, event: &InputEvent) -> anyhow::Result<()> {
        let _dpi = DpiScope::enter();
        match event {
            InputEvent::MoveTo(p) => {
                let display = primary()?;
                send_inputs(&[mouse(
                    normalized_absolute(p.x, display.width),
                    normalized_absolute(p.y, display.height),
                    0,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                )])?;
                // Absolute input is normalized to 0..65535; if rounding or
                // acceleration settings left the pointer elsewhere, place it.
                let mut at = POINT { x: 0, y: 0 };
                // SAFETY: writes the cursor position into `at`.
                if unsafe { GetCursorPos(&mut at) } != 0 && (at.x != p.x || at.y != p.y) {
                    // SAFETY: moves the cursor within the primary display.
                    unsafe { SetCursorPos(p.x, p.y) };
                }
                Ok(())
            }
            InputEvent::Button { button, down } => {
                let flags = match (button, down) {
                    (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
                    (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
                    (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
                    (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
                    (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
                    (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
                };
                send_inputs(&[mouse(0, 0, 0, flags)])
            }
            InputEvent::Wheel {
                vertical,
                horizontal,
            } => {
                let mut inputs = Vec::new();
                if *vertical != 0 {
                    inputs.push(mouse(0, 0, vertical * WHEEL_DELTA, MOUSEEVENTF_WHEEL));
                }
                if *horizontal != 0 {
                    inputs.push(mouse(0, 0, horizontal * WHEEL_DELTA, MOUSEEVENTF_HWHEEL));
                }
                send_inputs(&inputs)
            }
            InputEvent::Key { key, down } => {
                let (vk, extended) = virtual_key(*key)?;
                // SAFETY: layout lookup.
                let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
                let mut flags = if *down { 0 } else { KEYEVENTF_KEYUP };
                if extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                send_inputs(&[keyboard(vk, scan, flags)])
            }
            InputEvent::Text(c) => {
                let mut units = [0u16; 2];
                let inputs: Vec<INPUT> = c
                    .encode_utf16(&mut units)
                    .iter()
                    .flat_map(|unit| {
                        [
                            keyboard(0, *unit, KEYEVENTF_UNICODE),
                            keyboard(0, *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                        ]
                    })
                    .collect();
                send_inputs(&inputs)
            }
            InputEvent::Pause(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halterio_executables_are_recognized() {
        for own in [
            "halterio.exe",
            "Halterio-Engine.exe",
            "halterio-0.3.0-windows-x86_64.exe",
        ] {
            assert!(halterio_executable(own), "{own}");
        }
        for other in ["notepad.exe", "halterio", "halteriox.exe"] {
            assert!(!halterio_executable(other), "{other}");
        }
    }

    /// Names the apps under the pointer and in front, and whether a password
    /// field is focused:
    /// `cargo test -p halterio-engine --lib computer_use::windows -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the live desktop"]
    fn live_target() {
        let desktop = WindowsDesktop;
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: writes the cursor position.
        unsafe { GetCursorPos(&mut at) };
        let under = desktop.target(Some(ScreenPoint { x: at.x, y: at.y }));
        println!("under the pointer: {under:?}");
        println!("in front: {:?}", desktop.target(None));
        println!("this process: {:?}", app_for_pid(std::process::id()));
        println!("password field focused: {:?}", focused_password());
        assert!(app_for_pid(std::process::id()).own);
    }
}
