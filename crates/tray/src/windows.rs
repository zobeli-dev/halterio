//! The Windows notification area ("tray") icon, shown by the engine itself
//! from a thread with a hidden window: a left click opens the app, a right
//! click shows the menu. Explorer restarting (its `TaskbarCreated`
//! broadcast) adds the icon again.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
    SM_CYSMICON, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::{MenuItem, TrayAction, TrayMenu, menu_items};

/// The icon's callback message.
const WM_TRAY: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;
/// The app icon's resource id (`dist/windows/halterio.rc`).
const APP_ICON_RESOURCE: usize = 1;

struct Shared {
    menu: Mutex<TrayMenu>,
    on_action: Box<dyn Fn(TrayAction) + Send + Sync>,
}

/// The one tray's state, for the window procedure.
static SHARED: Mutex<Option<Arc<Shared>>> = Mutex::new(None);
/// `TaskbarCreated`'s message id.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub(crate) struct Tray {
    shared: Arc<Shared>,
    /// The hidden window, as an integer: `HWND` isn't `Send`.
    window: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Tray {
    pub(crate) fn start(on_action: Box<dyn Fn(TrayAction) + Send + Sync>) -> Option<Tray> {
        let shared = Arc::new(Shared {
            menu: Mutex::new(TrayMenu::default()),
            on_action,
        });
        *lock(&SHARED) = Some(shared.clone());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || run(ready_tx))
            .ok()?;
        match ready_rx.recv() {
            Ok(Some(window)) => Some(Tray {
                shared,
                window,
                thread: Some(thread),
            }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }

    pub(crate) fn set_menu(&self, menu: &TrayMenu) {
        *lock(&self.shared.menu) = menu.clone();
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.window as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        *lock(&SHARED) = None;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The tray thread: create the hidden window, add the icon, pump messages
/// until the window closes. Reports the window (or `None`) on `ready`.
fn run(ready: std::sync::mpsc::Sender<Option<isize>>) {
    let window = unsafe { create_window() };
    let Some(window) = window else {
        let _ = ready.send(None);
        return;
    };
    if !unsafe { add_icon(window) } {
        tracing::warn!("couldn't add the tray icon");
        unsafe {
            let _ = DestroyWindow(window);
        }
        let _ = ready.send(None);
        return;
    }
    let _ = ready.send(Some(window.0 as isize));
    let mut message = MSG::default();
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe fn create_window() -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class_name = w!("HalterioTrayWindow");
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // Zero when the class already exists (a second tray in this
        // process); creating the window still works then.
        RegisterClassW(&class);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(w!("TaskbarCreated")),
            Ordering::Relaxed,
        );
        // A hidden top-level window rather than a message-only one: only
        // top-level windows hear the TaskbarCreated broadcast.
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Halterio"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .inspect_err(|err| tracing::warn!(error = %err, "couldn't create the tray window"))
        .ok()
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    }
}

unsafe fn add_icon(window: HWND) -> bool {
    let mut data = icon_data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = unsafe { app_icon() };
    let tip: Vec<u16> = "Halterio".encode_utf16().collect();
    data.szTip[..tip.len()].copy_from_slice(&tip);
    unsafe { Shell_NotifyIconW(NIM_ADD, &data).as_bool() }
}

/// The executable's icon at the small-icon size, else the stock one.
unsafe fn app_icon() -> HICON {
    unsafe {
        let loaded = GetModuleHandleW(None).ok().and_then(|module| {
            LoadImageW(
                Some(module.into()),
                PCWSTR(APP_ICON_RESOURCE as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            )
            .ok()
        });
        match loaded {
            Some(handle) => HICON(handle.0),
            None => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

fn act(action: TrayAction) {
    let shared = lock(&SHARED).clone();
    if let Some(shared) = shared {
        (shared.on_action)(action);
    }
}

unsafe fn show_menu(window: HWND) {
    let Some(shared) = lock(&SHARED).clone() else {
        return;
    };
    let items = menu_items(&lock(&shared.menu), false);
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let mut actions = Vec::new();
        for item in items {
            let _ = match item {
                MenuItem::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                MenuItem::Disabled(label) => {
                    let label = wide(&label);
                    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(label.as_ptr()))
                }
                MenuItem::Action { label, action } => {
                    actions.push(action);
                    let label = wide(&label);
                    // Command ids start at 1: 0 is "dismissed".
                    AppendMenuW(menu, MF_STRING, actions.len(), PCWSTR(label.as_ptr()))
                }
            };
        }
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        // Without the foreground, the menu wouldn't close on a click
        // elsewhere (the documented TrackPopupMenu notification-icon dance).
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            cursor.x,
            cursor.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        let chosen = chosen.0 as usize;
        if let Some(action) = chosen.checked_sub(1).and_then(|index| actions.get(index)) {
            act(action.clone());
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match message {
            WM_TRAY => {
                match lparam.0 as u32 {
                    WM_LBUTTONUP => act(TrayAction::OpenApp),
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(window),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                let _ = DestroyWindow(window);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            other if other != 0 && other == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                add_icon(window);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}
