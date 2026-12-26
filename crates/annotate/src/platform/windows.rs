//! Windows: polled input, per-monitor-DPI displays and GDI screenshots.
//!
//! After Scrawl's Windows port (MIT, `src/capture/windows.rs` and
//! `docs/windows.md` there), trimmed to what Annotate needs. Nothing here
//! needs a permission: the pointer is `GetCursorPos`, buttons and Shift are
//! `GetAsyncKeyState` (physical state, so the primary button follows a swapped
//! mouse), and no hook is installed. Coordinates are physical pixels turned
//! into points per monitor ([`super::windows_geometry`]).
//!
//! Screenshots are a `BitBlt` of the monitor from the screen DC with the
//! pointer drawn in, scaled down with `HALFTONE`. Annotate's own windows (the
//! ink overlay, the capsule) aren't listed out: they're marked
//! `WDA_EXCLUDEFROMCAPTURE` ([`exclude_from_capture`]), which every capture
//! path, GDI included, honours (Windows 10 2004+), so `exclude` is unused.
use std::cell::Cell;
use std::ffi::c_void;

use anyhow::{Context, anyhow, ensure};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, GetDC, GetMonitorInfoW,
    HALFTONE, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode,
    StretchBlt,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetCursorPos, GetIconInfo,
    GetSystemMetrics, ICONINFO, SM_SWAPBUTTON, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
};
use windows::core::BOOL;

use super::windows_geometry::{self as geometry, Monitor};
use super::{Image, Input, Unavailable};
use crate::Display;

/// `MONITORINFOF_PRIMARY`.
const PRIMARY: u32 = 1;

thread_local! {
    static DPI_AWARE: Cell<bool> = const { Cell::new(false) };
}

/// Physical pixels on this thread, whatever the process declared (the
/// app's manifest says per-monitor v2; the headless example says nothing).
fn dpi_aware() {
    DPI_AWARE.with(|done| {
        if !done.get() {
            // SAFETY: changes only this thread's DPI awareness.
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
            done.set(true);
        }
    });
}

/// Windows' build number (`RtlGetVersion`, which no manifest shims).
fn build_number() -> Option<u32> {
    let mut info = windows::Win32::System::SystemInformation::OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<
            windows::Win32::System::SystemInformation::OSVERSIONINFOW,
        >() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a sized OSVERSIONINFOW.
    let status = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut info) };
    status.is_ok().then_some(info.dwBuildNumber)
}

pub fn availability() -> Result<(), Unavailable> {
    match build_number() {
        Some(build) if build < geometry::EXCLUDE_FROM_CAPTURE_BUILD => Err(Unavailable::OsVersion),
        _ => Ok(()),
    }
}

/// Windows asks nobody for screen recording.
pub fn request_screen_recording() {}

/// Leaves one of Annotate's windows (an `HWND`) out of every screen capture.
/// False when Windows refused (before 10 version 2004).
pub fn exclude_from_capture(hwnd: isize) -> bool {
    // SAFETY: a plain window attribute; a stale handle just fails.
    unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut c_void), WDA_EXCLUDEFROMCAPTURE) }
        .inspect_err(
            |e| tracing::warn!(error = %e, "Annotate couldn't leave a window out of capture"),
        )
        .is_ok()
}

fn key_down(key: u16) -> bool {
    // SAFETY: a plain key state query.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

pub fn input() -> Input {
    dpi_aware();
    let mut at = POINT::default();
    // SAFETY: plain queries; `at` outlives the call.
    let pointer = unsafe { GetCursorPos(&mut at) }
        .ok()
        .and_then(|()| monitor(unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) }))
        .map(|m| m.point(at.x, at.y))
        .unwrap_or_default();
    // Async key state is the physical button: the primary one is the right
    // when the buttons are swapped.
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
    let primary = if swapped { VK_RBUTTON } else { VK_LBUTTON };
    let shift = key_down(VK_SHIFT.0);
    let other =
        key_down(VK_CONTROL.0) || key_down(VK_MENU.0) || key_down(VK_LWIN.0) || key_down(VK_RWIN.0);
    Input {
        pointer,
        primary_down: key_down(primary.0),
        shift_alone: shift && !other,
    }
}

fn monitor(handle: HMONITOR) -> Option<Monitor> {
    if handle.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi_x, mut dpi_y) = (0, 0);
    // SAFETY: `info` is a sized MONITORINFO; a stale handle just fails.
    unsafe {
        GetMonitorInfoW(handle, &mut info).ok().ok()?;
        GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).ok()?;
    }
    let RECT {
        left,
        top,
        right,
        bottom,
    } = info.rcMonitor;
    Some(Monitor {
        id: handle.0 as usize as u32,
        rect: [left, top, right, bottom],
        dpi: dpi_x,
        primary: info.dwFlags & PRIMARY != 0,
    })
}

fn monitors() -> Vec<Monitor> {
    dpi_aware();
    unsafe extern "system" fn each(handle: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the Vec passed below, alive for the enumeration.
        let found = unsafe { &mut *(found.0 as *mut Vec<HMONITOR>) };
        found.push(handle);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `handles`, which outlives the call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(each),
            LPARAM(&mut handles as *mut Vec<HMONITOR> as isize),
        )
    };
    geometry::ordered(handles.into_iter().filter_map(monitor).collect())
}

/// The primary display first.
pub fn displays() -> Vec<Display> {
    monitors().iter().map(Monitor::display).collect()
}

/// The monitor behind a display, as it is now (it may have moved or
/// changed resolution since the recording started).
fn monitor_of(display: &Display) -> Option<Monitor> {
    dpi_aware();
    monitor(HMONITOR(display.id as i32 as isize as *mut c_void))
}

/// The pixel rectangle (left, top, width, height) of a display's area given
/// in its points, for placing Annotate's windows. `None` when the display is
/// gone.
pub fn display_pixels(
    display: &Display,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> Option<[i32; 4]> {
    monitor_of(display).map(|m| m.pixels(x, y, width, height))
}

/// Screenshots of one display.
pub struct ScreenSource {
    display: Display,
}

impl ScreenSource {
    pub fn new(display: Display) -> Self {
        Self { display }
    }

    /// The display as pixels no longer than `long_edge` on their long side.
    pub fn capture(&mut self, _exclude: &[u32], long_edge: u32) -> anyhow::Result<Image> {
        let monitor = monitor_of(&self.display).context("The recorded display is gone")?;
        capture(&monitor, long_edge)
    }
}

/// A device context and the bitmap selected into it, freed together.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut c_void,
    width: i32,
    height: i32,
}

impl Canvas {
    /// A top-down 32-bit DIB compatible with `screen`.
    fn new(screen: HDC, width: i32, height: i32) -> anyhow::Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: GDI objects created here are released in Drop.
        unsafe {
            let dc = CreateCompatibleDC(Some(screen));
            ensure!(!dc.is_invalid(), "CreateCompatibleDC failed");
            let mut bits = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bitmap) if !bits.is_null() => bitmap,
                Ok(bitmap) => {
                    let _ = DeleteObject(bitmap.into());
                    let _ = DeleteDC(dc);
                    return Err(anyhow!("CreateDIBSection gave no pixels"));
                }
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(anyhow!("CreateDIBSection failed: {e}"));
                }
            };
            let previous = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                previous,
                bits,
                width,
                height,
            })
        }
    }

    fn rgba(&self) -> Image {
        let len = self.width as usize * self.height as usize * 4;
        // SAFETY: the DIB holds width x height 32-bit pixels; GDI is flushed.
        let mut rgba = unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits.cast::<u8>(), len).to_vec()
        };
        geometry::bgra_to_rgba(&mut rgba);
        Image {
            width: self.width as u32,
            height: self.height as u32,
            rgba,
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: created in `new`; the bitmap is deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The screen DC, released on drop.
struct Screen(HDC);

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: from GetDC(None) below.
        unsafe { ReleaseDC(None, self.0) };
    }
}

fn capture(monitor: &Monitor, long_edge: u32) -> anyhow::Result<Image> {
    let (width, height) = (monitor.width(), monitor.height());
    ensure!(width > 0 && height > 0, "The display has no size");
    // SAFETY: GDI calls on DCs owned by `Screen` and `Canvas`.
    unsafe {
        let screen = GetDC(None);
        ensure!(!screen.is_invalid(), "Couldn’t open the screen");
        let screen = Screen(screen);
        let full = Canvas::new(screen.0, width, height)?;
        // CAPTUREBLT takes in other apps' layered windows (menus, tooltips).
        BitBlt(
            full.dc,
            0,
            0,
            width,
            height,
            Some(screen.0),
            monitor.rect[0],
            monitor.rect[1],
            SRCCOPY | CAPTUREBLT,
        )
        .map_err(|e| anyhow!("Couldn’t copy the screen: {e}"))?;
        // The pointer shows what the narration points at.
        draw_pointer(full.dc, monitor);
        let (w, h) = geometry::fit(width as u32, height as u32, long_edge);
        if (w as i32, h as i32) == (width, height) {
            return Ok(full.rgba());
        }
        let small = Canvas::new(screen.0, w as i32, h as i32)?;
        SetStretchBltMode(small.dc, HALFTONE);
        let _ = SetBrushOrgEx(small.dc, 0, 0, None);
        StretchBlt(
            small.dc,
            0,
            0,
            w as i32,
            h as i32,
            Some(full.dc),
            0,
            0,
            width,
            height,
            SRCCOPY,
        )
        .ok()
        .map_err(|e| anyhow!("Couldn’t scale the screen: {e}"))?;
        Ok(small.rgba())
    }
}

/// Draws the pointer where it is on `monitor`, as a screen capture would.
fn draw_pointer(dc: HDC, monitor: &Monitor) {
    let mut cursor = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries; GetIconInfo's bitmaps are deleted here.
    unsafe {
        if GetCursorInfo(&mut cursor).is_err()
            || cursor.flags.0 & CURSOR_SHOWING.0 == 0
            || !monitor.contains(cursor.ptScreenPos.x, cursor.ptScreenPos.y)
        {
            return;
        }
        let mut icon = ICONINFO::default();
        if GetIconInfo(cursor.hCursor.into(), &mut icon).is_err() {
            return;
        }
        let x = cursor.ptScreenPos.x - monitor.rect[0] - icon.xHotspot as i32;
        let y = cursor.ptScreenPos.y - monitor.rect[1] - icon.yHotspot as i32;
        let _ = DrawIconEx(dc, x, y, cursor.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
        for bitmap in [icon.hbmMask, icon.hbmColor] {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
            }
        }
    }
}

/// Windows-only checks that need a desktop session (CI's Windows runner has
/// one): `cargo test -p halterio-annotate -- --ignored`.
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use windows::Win32::Foundation::{COLORREF, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
        PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };
    use windows::core::w;

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    fn pump(for_: Duration) {
        let until = std::time::Instant::now() + for_;
        let mut msg = MSG::default();
        while std::time::Instant::now() < until {
            // SAFETY: a plain message loop for this thread's window.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A topmost magenta square at `rect` (pixels: left, top, width, height).
    fn magenta_window(rect: [i32; 4]) -> HWND {
        // SAFETY: a test window on this thread, destroyed by the caller.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: w!("HalterioAnnotateTest"),
                hbrBackground: CreateSolidBrush(COLORREF(0x00FF00FF)),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("HalterioAnnotateTest"),
                w!("Annotate test"),
                WS_POPUP,
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                None,
                None,
                Some(instance.into()),
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        }
    }

    fn magenta_at(image: &Image, x: u32, y: u32) -> bool {
        let i = ((y * image.width + x) * 4) as usize;
        let px = &image.rgba[i..i + 3];
        px[0] > 230 && px[1] < 30 && px[2] > 230
    }

    #[test]
    #[ignore = "needs a Windows desktop session"]
    fn displays_and_the_pointer_are_found() {
        let all = displays();
        assert!(!all.is_empty());
        println!("{all:?} pointer {:?}", input());
        assert!(super::super::display_at(input().pointer).is_some());
        assert!(availability().is_ok(), "{:?}", build_number());
    }

    #[test]
    #[ignore = "needs a Windows desktop session"]
    fn captures_the_screen_and_leaves_out_excluded_windows() {
        let display = displays()[0];
        let monitor = monitor_of(&display).unwrap();
        let square = [monitor.rect[0] + 200, monitor.rect[1] + 200, 300, 300];
        let hwnd = magenta_window(square);
        pump(Duration::from_millis(600));
        let mut source = ScreenSource::new(display);
        let full = u32::MAX;
        let shown = source.capture(&[], full).unwrap();
        assert_eq!(
            (shown.width as i32, shown.height as i32),
            (monitor.width(), monitor.height())
        );
        assert!(
            magenta_at(&shown, 350, 350),
            "the test window isn't on the captured screen"
        );
        assert!(exclude_from_capture(hwnd.0 as isize));
        pump(Duration::from_millis(600));
        let hidden = source.capture(&[], full).unwrap();
        assert!(
            !magenta_at(&hidden, 350, 350),
            "an excluded window was captured"
        );
        let small = source.capture(&[], 640).unwrap();
        assert!(small.width.max(small.height) <= 640);
        // SAFETY: created above on this thread.
        unsafe { DestroyWindow(hwnd).unwrap() };
    }
}
