//! Windows: toast banners and the taskbar overlay dot.
//!
//! - Toasts go through `ToastNotificationManager` under Halterio's
//!   AppUserModelID ([`APP_ID`]), registered per user with its name and
//!   icon under `HKCU\Software\Classes\AppUserModelId`, so any of its processes may
//!   post without a Start menu shortcut that carries the id (the background
//!   engine, a portable copy). The processes themselves keep the id Windows
//!   derives from the executable: an explicit one would split the taskbar
//!   button from shortcuts users already pinned. A toast with a target opens
//!   `halterio://notification/<target>` through protocol activation: Windows
//!   runs the registered `halterio.exe "<link>"`, which hands the link to the
//!   running app. That works after the posting process exited, and needs no
//!   COM activator.
//! - When sessions need the user, each of the app's taskbar buttons carries
//!   an overlay icon (`ITaskbarList3::SetOverlayIcon`): a plain red dot, the
//!   same for any count, like Teams'. The count is in the overlay's
//!   description, for screen readers.

use std::sync::{Mutex, mpsc};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, DestroyIcon, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetSystemMetrics, GetWindow,
    GetWindowLongW, GetWindowThreadProcessId, HICON, IsWindowVisible, SM_CXSMICON,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING};

use super::windows_render::{DotIcon, overlay_for};

/// The AppUserModelID Halterio's toasts are posted under.
pub const APP_ID: &str = "dev.halterio.app";

/// The app icon, the one in the executable's resources.
const APP_ICON: &[u8] = include_bytes!("../../../dist/windows/halterio.ico");

/// Post a toast. Blocking (WinRT activation); call off the UI thread.
pub(super) fn post(title: &str, body: &str, target: Option<&str>) {
    if let Err(err) = show_toast(&super::windows_render::toast_xml(title, body, target.map(super::link).as_deref())) {
        tracing::debug!(error = %err, "toast failed");
    }
}

fn show_toast(xml: &str) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    register_app_id();
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)
}

/// Name the id for the notification platform once per process, so its
/// toasts say "Halterio" beside the app's icon even without the installer's
/// shortcut. The shell reads a registration once per sign-in: an id it has
/// already shown keeps its old name and icon until the next one.
fn register_app_id() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let result = windows_registry::CURRENT_USER
            .create(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))
            .and_then(|key| {
                key.set_string("DisplayName", "Halterio")?;
                match icon_file() {
                    Some(icon) => key.set_string("IconUri", icon),
                    None => Ok(()),
                }
            });
        if let Err(err) = result {
            tracing::debug!(error = %err, "couldn't register the AppUserModelID");
        }
    });
}

/// The app icon as a PNG file, which is what the registration's `IconUri`
/// takes: `%LOCALAPPDATA%\Halterio\toast-icon.png`, written when missing or
/// out of date. Not under `HALTERIO_DATA_DIR`: the registration is the
/// user's, whichever data directory a process runs on.
fn icon_file() -> Option<String> {
    let png = super::windows_render::largest_png_frame(APP_ICON)?;
    let local = std::env::var_os("LOCALAPPDATA").filter(|dir| !dir.is_empty())?;
    let dir = std::path::PathBuf::from(local).join("Halterio");
    let path = dir.join("toast-icon.png");
    if !std::fs::read(&path).is_ok_and(|current| current == png) {
        // Written beside and renamed: the app and its engine may both be
        // here, and the shell may be reading the old file.
        let staged = dir.join(format!("toast-icon.png.{}", std::process::id()));
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&staged, png))
            .and_then(|()| std::fs::rename(&staged, &path));
        if let Err(err) = written {
            tracing::debug!(error = %err, "couldn't write the toast icon");
            let _ = std::fs::remove_file(&staged);
            if !path.exists() {
                return None;
            }
        }
    }
    path.into_os_string().into_string().ok()
}

/// Show the dot on the app's taskbar buttons while `count` is above 0, with
/// `count` in its description; 0 clears it. One worker applies updates in
/// order. A window whose taskbar button doesn't exist yet refuses the
/// overlay, so the worker retries a few times.
pub(super) fn set_badge(count: usize) {
    static WORKER: std::sync::OnceLock<Mutex<mpsc::Sender<usize>>> = std::sync::OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel::<usize>();
        let _ = std::thread::Builder::new()
            .name("notify-taskbar".into())
            .spawn(move || {
                // SAFETY: initializes COM on this thread, which owns no other
                // COM state; ITaskbarList wants a single-threaded apartment.
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                let taskbar: Option<ITaskbarList3> = unsafe {
                    CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                        .and_then(|taskbar: ITaskbarList3| taskbar.HrInit().map(|()| taskbar))
                        .inspect_err(|err| tracing::debug!(error = %err, "no taskbar"))
                        .ok()
                };
                let Some(taskbar) = taskbar else {
                    return;
                };
                // Kept for the worker's life, which is the process's.
                let mut dot = DotIcon::new();
                let mut pending: Option<(usize, u32)> = None;
                loop {
                    let next = match pending {
                        // Retry soon, unless a newer count arrives first.
                        Some(_) => receiver.recv_timeout(std::time::Duration::from_millis(500)),
                        None => receiver
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                    };
                    match next {
                        Ok(count) => pending = Some((count, 0)),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    // Only the latest count matters.
                    while let Ok(count) = receiver.try_recv() {
                        pending = Some((count, 0));
                    }
                    let Some((count, attempts)) = pending else {
                        continue;
                    };
                    let applied = apply_overlay(&taskbar, &mut dot, count);
                    pending = (!applied && attempts < 20).then_some((count, attempts + 1));
                }
            });
        Mutex::new(sender)
    });
    let _ = sender
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .send(count);
}

/// Set (or clear) the overlay on every taskbar button this process owns;
/// false when there was none to set it on, or Windows refused. The dot's
/// icon is built once and reused, but `SetOverlayIcon` is still called for
/// every new count: it is the only way to update the description.
fn apply_overlay(taskbar: &ITaskbarList3, dot: &mut DotIcon<HICON>, count: usize) -> bool {
    let windows = taskbar_windows();
    if windows.is_empty() {
        return false;
    }
    let (icon, description) = match overlay_for(count) {
        Some(description) => {
            // SAFETY: reads a system metric.
            let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
            // SAFETY: the old dot was created by `dot_icon`; the taskbar
            // keeps its own copy of any icon it was given.
            let icon = dot.get(size, dot_icon, |old| {
                let _ = unsafe { DestroyIcon(old) };
            });
            let Some(icon) = icon else {
                return false;
            };
            (icon, HSTRING::from(description))
        }
        None => (HICON::default(), HSTRING::new()),
    };
    let mut applied = true;
    for hwnd in windows {
        // SAFETY: `hwnd` is a live top-level window of this process, and the
        // taskbar copies the icon.
        let result = unsafe { taskbar.SetOverlayIcon(hwnd, icon, &description) };
        applied &= result.is_ok();
    }
    applied
}

/// Visible, unowned top-level windows of this process that aren't tool
/// windows: the ones with a taskbar button.
fn taskbar_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the Vec passed to EnumWindows below, alive for
        // the whole enumeration.
        unsafe {
            let found = &mut *(found.0 as *mut Vec<HWND>);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
            let tool = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if pid == std::process::id() && IsWindowVisible(hwnd).as_bool() && !owned && !tool {
                found.push(hwnd);
            }
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: `collect` only touches `found` through the LPARAM.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&mut found as *mut Vec<HWND> as isize)) };
    found
}

/// An icon of `size`×`size` 32-bit ARGB `pixels`, from
/// [`super::windows_render::dot_pixels`].
fn dot_icon(pixels: &[u32], size: usize) -> Option<HICON> {
    let color: Vec<u8> = pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect();
    // All zero: the alpha channel decides what shows.
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    // SAFETY: `color` holds size×size 32-bit pixels and `mask` a 1-bit plane
    // with WORD-aligned rows, as CreateIcon reads them.
    unsafe {
        CreateIcon(
            None,
            size as i32,
            size as i32,
            1,
            32,
            mask.as_ptr(),
            color.as_ptr(),
        )
    }
    .ok()
}
